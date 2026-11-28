package netenv

import (
	"context"
	"errors"
	"net"
	"net/http"
	"net/http/httptest"
	"sync/atomic"
	"testing"
)

type fakeHooks struct {
	allowProtect bool
	resolveOut   string
	resolveErr   error
	protectCalls atomic.Int32
	lastEpoch    atomic.Int64
	lastHost     string
}

func (f *fakeHooks) ProtectAndBind(_ int64, epoch int64) bool {
	f.protectCalls.Add(1)
	f.lastEpoch.Store(epoch)
	return f.allowProtect
}

func (f *fakeHooks) Resolve(host string, epoch int64) (string, error) {
	f.lastHost = host
	f.lastEpoch.Store(epoch)
	return f.resolveOut, f.resolveErr
}

type fakeGate struct {
	allow  bool
	called atomic.Int32
}

func (g *fakeGate) ApproveEndpoint(_ context.Context, _ net.IP) error {
	g.called.Add(1)
	if !g.allow {
		return errors.New("blocked by gate")
	}
	return nil
}

func TestEnvProtectAndBindEnforcedOnTCPAndUnconnectedUDP(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()

	accepted := make(chan struct{}, 1)
	go func() {
		c, err := ln.Accept()
		if err == nil {
			accepted <- struct{}{}
			_ = c.Close()
		}
	}()

	hooks := &fakeHooks{allowProtect: false}
	env := &Env{Hooks: hooks, NetworkEpoch: 42, RequireHooks: true}

	if _, err := env.DialContext(context.Background(), "tcp", ln.Addr().String()); !errors.Is(err, ErrProtectFailed) {
		t.Fatalf("expected ErrProtectFailed on TCP dial, got %v", err)
	}
	if _, err := env.ListenPacket(context.Background(), "udp4", "127.0.0.1:0"); !errors.Is(err, ErrProtectFailed) {
		t.Fatalf("expected ErrProtectFailed on UDP ListenPacket, got %v", err)
	}
	select {
	case <-accepted:
		t.Fatalf("TCP connection reached server despite ProtectAndBind=false")
	default:
	}

	hooks.allowProtect = true
	conn, err := env.DialContext(context.Background(), "tcp", ln.Addr().String())
	if err != nil {
		t.Fatalf("expected TCP dial to succeed when protected: %v", err)
	}
	_ = conn.Close()
	if hooks.lastEpoch.Load() != 42 || hooks.protectCalls.Load() < 3 {
		t.Fatalf("unexpected hook invocations: calls=%d epoch=%d", hooks.protectCalls.Load(), hooks.lastEpoch.Load())
	}

	pc, err := env.ListenPacket(context.Background(), "udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("expected UDP ListenPacket to succeed when protected: %v", err)
	}
	_ = pc.Close()
}

func TestEnvResolveValidationAndHTTPProxyBypass(t *testing.T) {
	t.Setenv("HTTP_PROXY", "http://127.0.0.1:1")
	t.Setenv("HTTPS_PROXY", "http://127.0.0.1:1")

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	hooks := &fakeHooks{allowProtect: true, resolveOut: `["127.0.0.1"]`}
	env := &Env{Hooks: hooks, NetworkEpoch: 9}
	resp, err := env.HTTPClient(0).Get(srv.URL)
	if err != nil {
		t.Fatalf("proxy-free HTTPClient failed despite bad env proxy: %v", err)
	}
	_ = resp.Body.Close()

	// Reject non-IP literal or bad JSON from Resolve hook.
	hooks.resolveOut = `["not-an-ip"]`
	if _, err := env.ResolveHost(context.Background(), "example.com"); err == nil {
		t.Fatalf("expected error for non-IP resolve response")
	}
	hooks.resolveOut = `[]`
	if _, err := env.ResolveHost(context.Background(), "example.com"); err == nil {
		t.Fatalf("expected error for empty resolve response")
	}
}

func TestEnvEndpointGateBlocksBeforeDial(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()

	hooks := &fakeHooks{allowProtect: true, resolveOut: `["198.51.100.1"]`}
	gate := &fakeGate{allow: false}
	env := &Env{Hooks: hooks, EndpointGate: gate}

	if _, err := env.DialContext(context.Background(), "tcp", "example.com:443"); err == nil {
		t.Fatalf("expected gate rejection")
	}
	if gate.called.Load() != 1 {
		t.Fatalf("expected gate called once, got %d", gate.called.Load())
	}
}

func TestEnvUnconnectedUDPGateBlocksWriteTo(t *testing.T) {
	hooks := &fakeHooks{allowProtect: true}
	gate := &fakeGate{allow: false}
	env := &Env{Hooks: hooks, EndpointGate: gate}

	pc, err := env.ListenPacket(context.Background(), "udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("ListenPacket: %v", err)
	}
	defer pc.Close()

	dst := &net.UDPAddr{IP: net.ParseIP("198.51.100.2"), Port: 3478}
	if _, err := pc.WriteTo([]byte("stun"), dst); err == nil {
		t.Fatalf("expected WriteTo to non-loopback IP to fail when EndpointGate rejects")
	}
	if gate.called.Load() != 1 {
		t.Fatalf("expected gate called once, got %d", gate.called.Load())
	}

	uc, err := env.ListenUDP(context.Background(), "udp4", &net.UDPAddr{IP: net.ParseIP("127.0.0.1")})
	if err != nil {
		t.Fatalf("ListenUDP: %v", err)
	}
	defer uc.Close()
	if _, err := uc.WriteToUDP([]byte("stun"), dst); err == nil {
		t.Fatalf("expected WriteToUDP to non-loopback IP to fail when EndpointGate rejects")
	}

	gate.allow = true
	if _, err := uc.WriteToUDP([]byte("stun"), dst); err != nil {
		// Socket write itself may fail in offline sandbox on ENETUNREACH or succeed locally,
		// as long as EndpointGate approved it rather than blocking.
		if errors.Is(err, errors.New("blocked by gate")) || err.Error() == "blocked by gate" {
			t.Fatalf("expected gate approval once allow=true, got %v", err)
		}
	}
	if gate.called.Load() < 3 {
		t.Fatalf("expected gate called on each rejected/unapproved IP, got %d", gate.called.Load())
	}
}
