package netenv

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/http"
	"net/netip"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/pion/transport/v4"
)

// Hooks matches mobile.NetworkHooks and runtime socket/DNS protection callbacks.
type Hooks interface {
	ProtectAndBind(fd int64, networkEpoch int64) bool
	Resolve(host string, networkEpoch int64) (string, error)
}

// EndpointGate approves external destination IPs before any packet is sent (macOS TUN route plan).
type EndpointGate interface {
	ApproveEndpoint(ctx context.Context, ip net.IP) error
}

// Env enforces ProtectAndBind, physical interface binding, DNS hooks, endpoint gating, and proxy-free HTTP.
type Env struct {
	Hooks           Hooks
	NetworkEpoch    int64
	PhysicalIfIndex int
	ResolverAddrs   []string
	EndpointGate    EndpointGate
	RequireHooks    bool
}

var (
	// ErrProtectFailed indicates ProtectAndBind returned false; the socket was closed prior to connect/send.
	ErrProtectFailed = errors.New("socket protect_and_bind rejected")
	// ErrHooksMissing indicates RequireHooks was set without a Hooks implementation.
	ErrHooksMissing = errors.New("network hooks required")
)

// ResolveHost resolves a hostname or IP literal using Hooks.Resolve (JSON array of IP literals).
func (e *Env) ResolveHost(ctx context.Context, host string) ([]net.IP, error) {
	if ip := net.ParseIP(host); ip != nil {
		return []net.IP{ip}, nil
	}
	if e != nil && e.Hooks != nil {
		raw, err := e.Hooks.Resolve(host, e.NetworkEpoch)
		if err != nil {
			return nil, fmt.Errorf("resolve hook failed: %w", err)
		}
		var strs []string
		if err := json.Unmarshal([]byte(raw), &strs); err != nil {
			return nil, fmt.Errorf("resolve hook returned non-json: %w", err)
		}
		ips := make([]net.IP, 0, len(strs))
		for _, s := range strs {
			ip := net.ParseIP(s)
			if ip == nil {
				return nil, fmt.Errorf("resolve hook returned non-ip literal")
			}
			ips = append(ips, ip)
		}
		if len(ips) == 0 {
			return nil, fmt.Errorf("resolve hook returned empty address list")
		}
		return ips, nil
	}
	if e != nil && e.RequireHooks {
		return nil, ErrHooksMissing
	}
	resolver := &net.Resolver{}
	if e != nil && (e.PhysicalIfIndex > 0 || len(e.ResolverAddrs) > 0) {
		resolvers := e.ResolverAddrs
		if len(resolvers) == 0 {
			resolvers = []string{"1.1.1.1:53", "8.8.8.8:53"}
		}
		resolver = &net.Resolver{
			PreferGo: true,
			Dial: func(dCtx context.Context, network, _ string) (net.Conn, error) {
				d := &net.Dialer{Timeout: 5 * time.Second, Control: e.Control()}
				var lastErr error
				for _, srv := range resolvers {
					if host, _, err := net.SplitHostPort(srv); err == nil {
						if sip := net.ParseIP(host); sip != nil {
							if err := e.ApproveIP(dCtx, sip); err != nil {
								lastErr = err
								continue
							}
						}
					}
					c, err := d.DialContext(dCtx, network, srv)
					if err == nil {
						return c, nil
					}
					lastErr = err
				}
				if lastErr == nil {
					lastErr = fmt.Errorf("no bound dns resolver reachable")
				}
				return nil, lastErr
			},
		}
	}
	ips, err := resolver.LookupIP(ctx, "ip", host)
	if err != nil {
		return nil, err
	}
	if len(ips) == 0 {
		return nil, fmt.Errorf("no addresses resolved")
	}
	return ips, nil
}

// Control returns a net.Dialer/net.ListenConfig Control callback enforcing ProtectAndBind and Darwin ifindex binding.
func (e *Env) Control() func(network, address string, c syscall.RawConn) error {
	return func(network, address string, c syscall.RawConn) error {
		if e != nil && e.RequireHooks && e.Hooks == nil {
			return ErrProtectFailed
		}
		var hookErr error
		ctrlErr := c.Control(func(fd uintptr) {
			if e != nil && e.PhysicalIfIndex > 0 {
				if err := bindIfIndex(fd, network, e.PhysicalIfIndex); err != nil {
					hookErr = err
					return
				}
			}
			if e != nil && e.Hooks != nil {
				if !e.Hooks.ProtectAndBind(int64(fd), e.NetworkEpoch) {
					hookErr = ErrProtectFailed
					return
				}
			}
		})
		if ctrlErr != nil {
			return ctrlErr
		}
		return hookErr
	}
}

// ApproveIP runs EndpointGate if configured before dialing or sending to ip.
func (e *Env) ApproveIP(ctx context.Context, ip net.IP) error {
	if e != nil && e.EndpointGate != nil && ip != nil && !ip.IsLoopback() {
		return e.EndpointGate.ApproveEndpoint(ctx, ip)
	}
	return nil
}

// DialContext resolves host via ResolveHost, checks EndpointGate, and dials with ProtectAndBind/ifindex Control.
func (e *Env) DialContext(ctx context.Context, network, addr string) (net.Conn, error) {
	host, port, err := net.SplitHostPort(addr)
	if err != nil {
		return nil, err
	}
	ips, err := e.ResolveHost(ctx, host)
	if err != nil {
		return nil, err
	}
	dialer := &net.Dialer{
		Timeout:   10 * time.Second,
		KeepAlive: -1,
		Control:   e.Control(),
	}
	var lastErr error
	for _, ip := range ips {
		if err := e.ApproveIP(ctx, ip); err != nil {
			lastErr = err
			continue
		}
		conn, dialErr := dialer.DialContext(ctx, network, net.JoinHostPort(ip.String(), port))
		if dialErr == nil {
			return conn, nil
		}
		lastErr = dialErr
	}
	if lastErr == nil {
		lastErr = fmt.Errorf("no reachable addresses")
	}
	return nil, lastErr
}

// ListenPacket opens a UDP/packet socket with ProtectAndBind and Darwin ifindex Control enforced prior to bind/sendto.
// When EndpointGate is set, outbound datagrams run ApproveIP before transmitting to any new non-loopback IP.
func (e *Env) ListenPacket(ctx context.Context, network, address string) (net.PacketConn, error) {
	if ctx == nil {
		ctx = context.Background()
	}
	lc := &net.ListenConfig{Control: e.Control()}
	pc, err := lc.ListenPacket(ctx, network, address)
	if err != nil {
		return nil, err
	}
	return e.wrapPacketConn(ctx, pc), nil
}

// ListenUDP opens a transport.UDPConn with ProtectAndBind, Darwin ifindex Control, and EndpointGate enforced.
func (e *Env) ListenUDP(ctx context.Context, network string, laddr *net.UDPAddr) (transport.UDPConn, error) {
	addr := ""
	if laddr != nil {
		addr = laddr.String()
	}
	pc, err := e.ListenPacket(ctx, network, addr)
	if err != nil {
		return nil, err
	}
	if uc, ok := pc.(transport.UDPConn); ok {
		return uc, nil
	}
	_ = pc.Close()
	return nil, fmt.Errorf("expected transport.UDPConn, got %T", pc)
}

type approvedConnBase struct {
	ctx      context.Context
	env      *Env
	approved sync.Map
}

func newApprovedConnBase(ctx context.Context, env *Env) *approvedConnBase {
	if ctx == nil {
		ctx = context.Background()
	}
	return &approvedConnBase{ctx: ctx, env: env}
}

func (b *approvedConnBase) approveIP(ip net.IP) error {
	if b == nil || b.env == nil || b.env.EndpointGate == nil || ip == nil || ip.IsLoopback() {
		return nil
	}
	if ip4 := ip.To4(); ip4 != nil {
		ip = ip4
	}
	key := ip.String()
	if _, ok := b.approved.Load(key); ok {
		return nil
	}
	if err := b.env.ApproveIP(b.ctx, ip); err != nil {
		return err
	}
	b.approved.Store(key, struct{}{})
	return nil
}

func (b *approvedConnBase) approveAddr(addr net.Addr) error {
	if addr == nil {
		return nil
	}
	switch a := addr.(type) {
	case *net.UDPAddr:
		return b.approveIP(a.IP)
	case *net.IPAddr:
		return b.approveIP(a.IP)
	case *net.TCPAddr:
		return b.approveIP(a.IP)
	default:
		host, _, err := net.SplitHostPort(addr.String())
		if err != nil {
			host = addr.String()
		}
		return b.approveIP(net.ParseIP(strings.Trim(host, "[]")))
	}
}

func (e *Env) wrapPacketConn(ctx context.Context, pc net.PacketConn) net.PacketConn {
	if e == nil || e.EndpointGate == nil {
		return pc
	}
	base := newApprovedConnBase(ctx, e)
	if uc, ok := pc.(*net.UDPConn); ok {
		return &approvedUDPConn{UDPConn: uc, base: base}
	}
	return &approvedPacketConn{PacketConn: pc, base: base}
}

type approvedPacketConn struct {
	net.PacketConn
	base *approvedConnBase
}

func (c *approvedPacketConn) WriteTo(p []byte, addr net.Addr) (int, error) {
	if err := c.base.approveAddr(addr); err != nil {
		return 0, err
	}
	return c.PacketConn.WriteTo(p, addr)
}

type approvedUDPConn struct {
	*net.UDPConn
	base *approvedConnBase
}

func (c *approvedUDPConn) WriteTo(p []byte, addr net.Addr) (int, error) {
	if err := c.base.approveAddr(addr); err != nil {
		return 0, err
	}
	return c.UDPConn.WriteTo(p, addr)
}

func (c *approvedUDPConn) WriteToUDP(b []byte, addr *net.UDPAddr) (int, error) {
	if addr != nil {
		if err := c.base.approveIP(addr.IP); err != nil {
			return 0, err
		}
	}
	return c.UDPConn.WriteToUDP(b, addr)
}

func (c *approvedUDPConn) WriteToUDPAddrPort(b []byte, addr netip.AddrPort) (int, error) {
	if addr.IsValid() {
		if err := c.base.approveIP(net.IP(addr.Addr().AsSlice())); err != nil {
			return 0, err
		}
	}
	return c.UDPConn.WriteToUDPAddrPort(b, addr)
}

func (c *approvedUDPConn) WriteMsgUDP(b, oob []byte, addr *net.UDPAddr) (int, int, error) {
	if addr != nil {
		if err := c.base.approveIP(addr.IP); err != nil {
			return 0, 0, err
		}
	}
	return c.UDPConn.WriteMsgUDP(b, oob, addr)
}

func (c *approvedUDPConn) WriteMsgUDPAddrPort(b, oob []byte, addr netip.AddrPort) (int, int, error) {
	if addr.IsValid() {
		if err := c.base.approveIP(net.IP(addr.Addr().AsSlice())); err != nil {
			return 0, 0, err
		}
	}
	return c.UDPConn.WriteMsgUDPAddrPort(b, oob, addr)
}

// HTTPTransport returns a proxy-free http.Transport bound to e.DialContext.
func (e *Env) HTTPTransport() *http.Transport {
	return &http.Transport{
		Proxy:                 nil,
		DialContext:           e.DialContext,
		TLSHandshakeTimeout:   10 * time.Second,
		ResponseHeaderTimeout: 20 * time.Second,
		ExpectContinueTimeout: 1 * time.Second,
		MaxIdleConns:          32,
		MaxIdleConnsPerHost:   8,
		IdleConnTimeout:       90 * time.Second,
	}
}

// HTTPClient returns a proxy-free *http.Client using e.HTTPTransport.
func (e *Env) HTTPClient(timeout time.Duration) *http.Client {
	return &http.Client{
		Timeout:   timeout,
		Transport: e.HTTPTransport(),
	}
}

// PionNet adapts Env to Pion's transport.Net so ICE/TURN/DTLS/SCTP enforce ProtectAndBind and Resolve.
type PionNet struct {
	Env     *Env
	LocalIP string
	ctx     context.Context
	mu      sync.Mutex
}

// NewPionNet constructs a transport.Net backed by Env.
func NewPionNet(ctx context.Context, env *Env) *PionNet {
	if ctx == nil {
		ctx = context.Background()
	}
	return &PionNet{Env: env, ctx: ctx}
}

func (n *PionNet) ListenPacket(network string, address string) (net.PacketConn, error) {
	return n.Env.ListenPacket(n.ctx, network, address)
}

func (n *PionNet) ListenUDP(network string, locAddr *net.UDPAddr) (transport.UDPConn, error) {
	return n.Env.ListenUDP(n.ctx, network, locAddr)
}

type wrappedTCPListener struct{ *net.TCPListener }

func (w *wrappedTCPListener) AcceptTCP() (transport.TCPConn, error) {
	return w.TCPListener.AcceptTCP()
}

func (n *PionNet) ListenTCP(network string, laddr *net.TCPAddr) (transport.TCPListener, error) {
	addr := ""
	if laddr != nil {
		addr = laddr.String()
	}
	ln, err := (&net.ListenConfig{Control: n.Env.Control()}).Listen(n.ctx, network, addr)
	if err != nil {
		return nil, err
	}
	tl, ok := ln.(*net.TCPListener)
	if !ok {
		_ = ln.Close()
		return nil, fmt.Errorf("expected *net.TCPListener, got %T", ln)
	}
	return &wrappedTCPListener{tl}, nil
}

func (n *PionNet) Dial(network, address string) (net.Conn, error) {
	return n.Env.DialContext(n.ctx, network, address)
}

func (n *PionNet) DialUDP(network string, laddr, raddr *net.UDPAddr) (transport.UDPConn, error) {
	if raddr != nil {
		if err := n.Env.ApproveIP(n.ctx, raddr.IP); err != nil {
			return nil, err
		}
	}
	d := &net.Dialer{Timeout: 10 * time.Second, Control: n.Env.Control()}
	if laddr != nil {
		d.LocalAddr = laddr
	}
	conn, err := d.DialContext(n.ctx, network, raddr.String())
	if err != nil {
		return nil, err
	}
	uc, ok := conn.(*net.UDPConn)
	if !ok {
		_ = conn.Close()
		return nil, fmt.Errorf("expected *net.UDPConn, got %T", conn)
	}
	return uc, nil
}

func (n *PionNet) DialTCP(network string, laddr, raddr *net.TCPAddr) (transport.TCPConn, error) {
	if raddr != nil {
		if err := n.Env.ApproveIP(n.ctx, raddr.IP); err != nil {
			return nil, err
		}
	}
	d := &net.Dialer{Timeout: 10 * time.Second, Control: n.Env.Control()}
	if laddr != nil {
		d.LocalAddr = laddr
	}
	conn, err := d.DialContext(n.ctx, network, raddr.String())
	if err != nil {
		return nil, err
	}
	tc, ok := conn.(*net.TCPConn)
	if !ok {
		_ = conn.Close()
		return nil, fmt.Errorf("expected *net.TCPConn, got %T", conn)
	}
	return tc, nil
}

func (n *PionNet) ResolveIPAddr(network, address string) (*net.IPAddr, error) {
	ips, err := n.Env.ResolveHost(n.ctx, address)
	if err != nil {
		return nil, err
	}
	return &net.IPAddr{IP: pickFamilyIP(network, ips)}, nil
}

func (n *PionNet) ResolveUDPAddr(network, address string) (*net.UDPAddr, error) {
	host, portStr, err := net.SplitHostPort(address)
	if err != nil {
		return nil, err
	}
	port, err := strconv.Atoi(portStr)
	if err != nil {
		return nil, err
	}
	ips, err := n.Env.ResolveHost(n.ctx, host)
	if err != nil {
		return nil, err
	}
	return &net.UDPAddr{IP: pickFamilyIP(network, ips), Port: port}, nil
}

func (n *PionNet) ResolveTCPAddr(network, address string) (*net.TCPAddr, error) {
	host, portStr, err := net.SplitHostPort(address)
	if err != nil {
		return nil, err
	}
	port, err := strconv.Atoi(portStr)
	if err != nil {
		return nil, err
	}
	ips, err := n.Env.ResolveHost(n.ctx, host)
	if err != nil {
		return nil, err
	}
	return &net.TCPAddr{IP: pickFamilyIP(network, ips), Port: port}, nil
}

func pickFamilyIP(network string, ips []net.IP) net.IP {
	wantV4 := len(network) > 0 && network[len(network)-1] == '4'
	wantV6 := len(network) > 0 && network[len(network)-1] == '6'
	for _, ip := range ips {
		isV4 := ip.To4() != nil
		if wantV4 && isV4 {
			return ip
		}
		if wantV6 && !isV4 {
			return ip
		}
	}
	return ips[0]
}

func (n *PionNet) Interfaces() ([]*transport.Interface, error) {
	ifaces, err := net.Interfaces()
	if err == nil && len(ifaces) > 0 {
		result := make([]*transport.Interface, 0, len(ifaces))
		for i := range ifaces {
			ifc := transport.NewInterface(ifaces[i])
			if addrs, addrErr := ifaces[i].Addrs(); addrErr == nil {
				for _, addr := range addrs {
					ifc.AddAddress(addr)
				}
			}
			result = append(result, ifc)
		}
		return result, nil
	}
	return []*transport.Interface{
		{Interface: net.Interface{Index: 1, MTU: 1500, Name: "lo", Flags: net.FlagUp | net.FlagLoopback}},
	}, nil
}

func (n *PionNet) InterfaceByIndex(index int) (*transport.Interface, error) {
	ifaces, err := n.Interfaces()
	if err != nil {
		return nil, err
	}
	for _, ifc := range ifaces {
		if ifc.Index == index {
			return ifc, nil
		}
	}
	return nil, fmt.Errorf("interface index %d not found", index)
}

func (n *PionNet) InterfaceByName(name string) (*transport.Interface, error) {
	ifaces, err := n.Interfaces()
	if err != nil {
		return nil, err
	}
	for _, ifc := range ifaces {
		if ifc.Name == name {
			return ifc, nil
		}
	}
	return nil, fmt.Errorf("interface %s not found", name)
}

func (n *PionNet) CreateDialer(dialer *net.Dialer) transport.Dialer {
	if dialer == nil {
		dialer = &net.Dialer{Timeout: 10 * time.Second}
	}
	cp := *dialer
	origControl := cp.Control
	envCtrl := n.Env.Control()
	cp.Control = func(network, address string, c syscall.RawConn) error {
		if err := envCtrl(network, address, c); err != nil {
			return err
		}
		if origControl != nil {
			return origControl(network, address, c)
		}
		return nil
	}
	return &cp
}

func (n *PionNet) CreateListenConfig(lc *net.ListenConfig) transport.ListenConfig {
	if lc == nil {
		lc = &net.ListenConfig{}
	}
	cp := *lc
	origControl := cp.Control
	envCtrl := n.Env.Control()
	cp.Control = func(network, address string, c syscall.RawConn) error {
		if err := envCtrl(network, address, c); err != nil {
			return err
		}
		if origControl != nil {
			return origControl(network, address, c)
		}
		return nil
	}
	return &cp
}
