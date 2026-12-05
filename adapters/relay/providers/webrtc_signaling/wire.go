package webrtcsignaling

import (
	"context"
	"crypto"
	"crypto/sha256"
	"crypto/subtle"
	"crypto/tls"
	"crypto/x509"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"net"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"fracture.local/relay/providers/webrtc_signaling/recovery"
	"whitelist-bypass/relay/tunnel"
)

const (
	// LogicalServiceXrayV1 is the sole service name accepted by Fracture's Telemost wire v1 creator.
	LogicalServiceXrayV1 = "fracture-xray-v1"

	// Dedicated Fracture wire v1 frame types (disjoint from stock RelayBridge 0x01..0x09).
	msgServiceOpen  byte = 0x20
	msgServiceOK    byte = 0x21
	msgServiceErr   byte = 0x22
	msgServiceData  byte = 0x23
	msgServiceClose byte = 0x24

	streamHandshakeTimeout = 15 * time.Second
	streamReadChunkSize    = 32 * 1024
)

// SPKISHA256 computes the lowercase hex SHA-256 digest of cert's DER SubjectPublicKeyInfo.
func SPKISHA256(cert *x509.Certificate) string {
	sum := sha256.Sum256(cert.RawSubjectPublicKeyInfo)
	return hex.EncodeToString(sum[:])
}

// ClientTLSConfig builds an mTLS client config that pins the creator's SPKI SHA-256
// and presents the operator-issued client certificate.
func ClientTLSConfig(clientCert tls.Certificate, creatorSPKISHA256 string) (*tls.Config, error) {
	expected, err := hex.DecodeString(strings.TrimSpace(creatorSPKISHA256))
	if err != nil || len(expected) != sha256.Size {
		return nil, errors.New("invalid creator_spki_sha256")
	}
	return &tls.Config{
		Certificates:       []tls.Certificate{clientCert},
		MinVersion:         tls.VersionTLS13,
		InsecureSkipVerify: true, // Leaf certificate validity and SPKI pin are enforced in VerifyPeerCertificate.
		VerifyPeerCertificate: func(rawCerts [][]byte, _ [][]*x509.Certificate) error {
			if len(rawCerts) == 0 {
				return errors.New("creator presented no certificate")
			}
			cert, err := x509.ParseCertificate(rawCerts[0])
			if err != nil {
				return fmt.Errorf("parse creator certificate: %w", err)
			}
			now := time.Now()
			if now.Before(cert.NotBefore) || now.After(cert.NotAfter) {
				return errors.New("creator certificate expired or not yet valid")
			}
			sum := sha256.Sum256(cert.RawSubjectPublicKeyInfo)
			if subtle.ConstantTimeCompare(sum[:], expected) != 1 {
				return errors.New("creator spki pin mismatch")
			}
			return nil
		},
	}, nil
}

// CreatorACL defines client verification and revocation policy for the Telemost creator.
type CreatorACL struct {
	ClientCAPEM        string
	AllowedClientSPKIs []string
	RevokedSPKIs       []string
	RevokedSerialsHex  []string
}

// CreatorTLSConfig builds an mTLS server config enforcing client cert, CA/allowlist, and revocation.
func CreatorTLSConfig(creatorCert tls.Certificate, acl CreatorACL) (*tls.Config, error) {
	var caPool *x509.CertPool
	if strings.TrimSpace(acl.ClientCAPEM) != "" {
		caPool = x509.NewCertPool()
		if !caPool.AppendCertsFromPEM([]byte(acl.ClientCAPEM)) {
			return nil, errors.New("invalid client_ca_pem")
		}
	}

	allowed := make(map[string]struct{}, len(acl.AllowedClientSPKIs))
	for _, s := range acl.AllowedClientSPKIs {
		s = strings.ToLower(strings.TrimSpace(s))
		if s != "" {
			allowed[s] = struct{}{}
		}
	}
	if caPool == nil && len(allowed) == 0 {
		return nil, errors.New("creator ACL requires client_ca_pem or allowed_client_spkis")
	}

	revokedSPKI := make(map[string]struct{}, len(acl.RevokedSPKIs))
	for _, s := range acl.RevokedSPKIs {
		s = strings.ToLower(strings.TrimSpace(s))
		if s != "" {
			revokedSPKI[s] = struct{}{}
		}
	}
	revokedSerials := make(map[string]struct{}, len(acl.RevokedSerialsHex))
	for _, s := range acl.RevokedSerialsHex {
		s = strings.ToLower(strings.TrimSpace(s))
		if s != "" {
			revokedSerials[s] = struct{}{}
		}
	}

	return &tls.Config{
		Certificates: []tls.Certificate{creatorCert},
		MinVersion:   tls.VersionTLS13,
		ClientAuth:   tls.RequireAnyClientCert,
		VerifyPeerCertificate: func(rawCerts [][]byte, _ [][]*x509.Certificate) error {
			if len(rawCerts) == 0 {
				return errors.New("client certificate required")
			}
			cert, err := x509.ParseCertificate(rawCerts[0])
			if err != nil {
				return fmt.Errorf("parse client certificate: %w", err)
			}
			now := time.Now()
			if now.Before(cert.NotBefore) || now.After(cert.NotAfter) {
				return errors.New("client certificate expired or not yet valid")
			}

			if caPool != nil {
				inter := x509.NewCertPool()
				for _, raw := range rawCerts[1:] {
					if ic, err := x509.ParseCertificate(raw); err == nil {
						inter.AddCert(ic)
					}
				}
				if _, err := cert.Verify(x509.VerifyOptions{
					Roots:         caPool,
					Intermediates: inter,
					CurrentTime:   now,
					KeyUsages:     []x509.ExtKeyUsage{x509.ExtKeyUsageClientAuth},
				}); err != nil {
					return fmt.Errorf("client certificate chain rejected: %w", err)
				}
			}

			spki := SPKISHA256(cert)
			if _, rev := revokedSPKI[spki]; rev {
				return errors.New("client certificate spki revoked")
			}
			if cert.SerialNumber != nil {
				serialHex := strings.ToLower(cert.SerialNumber.Text(16))
				if _, rev := revokedSerials[serialHex]; rev {
					return errors.New("client certificate serial revoked")
				}
			}
			if len(allowed) > 0 {
				if _, ok := allowed[spki]; !ok {
					return errors.New("client certificate spki not in allowlist")
				}
			}
			return nil
		},
	}, nil
}

// tunnelAddr satisfies net.Addr for virtual streams over DataTunnel.
type tunnelAddr string

func (a tunnelAddr) Network() string { return "telemost-sfu" }
func (a tunnelAddr) String() string  { return string(a) }

// tunnelStreamConn adapts a framed stream ID over tunnel.DataTunnel into a net.Conn for crypto/tls.
type tunnelStreamConn struct {
	id     uint32
	sendFn func(context.Context, uint32, byte, []byte) error

	readMu     sync.Mutex
	buf        []byte
	inCh       chan []byte
	ctx        context.Context
	cancel     context.CancelFunc
	closeOnce  sync.Once
	peerClosed bool // Set before cancelling ctx, read after receiving from Done.

	readDeadline atomic.Int64
	writeMu      sync.Mutex
	writeContext context.Context
	writeCancel  context.CancelCauseFunc
	writeTimer   *time.Timer
}

func newTunnelStreamConn(id uint32, sendFn func(context.Context, uint32, byte, []byte) error) *tunnelStreamConn {
	ctx, cancel := context.WithCancel(context.Background())
	writeCtx, writeCancel := context.WithCancelCause(ctx)
	return &tunnelStreamConn{
		id:           id,
		sendFn:       sendFn,
		inCh:         make(chan []byte, 256),
		ctx:          ctx,
		cancel:       cancel,
		writeContext: writeCtx,
		writeCancel:  writeCancel,
	}
}

func (c *tunnelStreamConn) pushData(data []byte) {
	cp := make([]byte, len(data))
	copy(cp, data)
	select {
	case <-c.ctx.Done():
	case c.inCh <- cp:
	}
}

func (c *tunnelStreamConn) stop() {
	c.cancel()
	_ = c.SetWriteDeadline(time.Time{})
}

func (c *tunnelStreamConn) closeLocal() {
	c.closeOnce.Do(c.stop)
}

func (c *tunnelStreamConn) closePeer() {
	c.closeOnce.Do(func() {
		c.peerClosed = true
		c.stop()
	})
}

// waitForFirstData gives the creator a separate budget before TLS starts reading.
func (c *tunnelStreamConn) waitForFirstData(timeout time.Duration) bool {
	c.readMu.Lock()
	defer c.readMu.Unlock()

	timer := time.NewTimer(timeout)
	defer timer.Stop()
	select {
	case <-c.ctx.Done():
		return false
	case <-timer.C:
		return false
	case c.buf = <-c.inCh:
		return true
	}
}

func (c *tunnelStreamConn) Read(p []byte) (int, error) {
	c.readMu.Lock()
	defer c.readMu.Unlock()

	if len(c.buf) > 0 {
		n := copy(p, c.buf)
		c.buf = c.buf[n:]
		return n, nil
	}

	var timer *time.Timer
	var timerCh <-chan time.Time
	if dl := c.readDeadline.Load(); dl > 0 {
		d := time.Until(time.Unix(0, dl))
		if d <= 0 {
			return 0, osDeadlineErr("read")
		}
		timer = time.NewTimer(d)
		defer timer.Stop()
		timerCh = timer.C
	}

	var chunk []byte
	select {
	case <-c.ctx.Done():
		if !c.peerClosed {
			return 0, io.EOF
		}
		// Data frames precede the peer's close frame on the ordered carrier.
		select {
		case chunk = <-c.inCh:
		default:
			return 0, io.EOF
		}
	case <-timerCh:
		return 0, osDeadlineErr("read")
	case chunk = <-c.inCh:
	}
	n := copy(p, chunk)
	if n < len(chunk) {
		c.buf = chunk[n:]
	}
	return n, nil
}

func (c *tunnelStreamConn) Write(p []byte) (int, error) {
	select {
	case <-c.ctx.Done():
		return 0, net.ErrClosed
	default:
	}
	c.writeMu.Lock()
	ctx := c.writeContext
	c.writeMu.Unlock()
	const maxChunk = 16 * 1024
	total := 0
	for len(p) > 0 {
		chunk := p
		if len(chunk) > maxChunk {
			chunk = chunk[:maxChunk]
		}
		if err := c.sendFn(ctx, c.id, msgServiceData, chunk); err != nil {
			if cause := context.Cause(ctx); cause != nil {
				err = cause
			}
			switch {
			case errors.Is(err, context.DeadlineExceeded):
				return total, osDeadlineErr("write")
			case errors.Is(err, context.Canceled):
				return total, net.ErrClosed
			default:
				return total, err
			}
		}
		total += len(chunk)
		p = p[len(chunk):]
	}
	return total, nil
}

func (c *tunnelStreamConn) Close() error {
	c.closeOnce.Do(func() {
		c.stop()
		_ = c.sendFn(context.Background(), c.id, msgServiceClose, nil)
	})
	return nil
}

func (c *tunnelStreamConn) LocalAddr() net.Addr  { return tunnelAddr("local") }
func (c *tunnelStreamConn) RemoteAddr() net.Addr { return tunnelAddr(LogicalServiceXrayV1) }

func (c *tunnelStreamConn) SetDeadline(t time.Time) error {
	_ = c.SetReadDeadline(t)
	return c.SetWriteDeadline(t)
}

func (c *tunnelStreamConn) SetReadDeadline(t time.Time) error {
	if t.IsZero() {
		c.readDeadline.Store(0)
	} else {
		c.readDeadline.Store(t.UnixNano())
	}
	return nil
}

func (c *tunnelStreamConn) SetWriteDeadline(t time.Time) error {
	c.writeMu.Lock()
	defer c.writeMu.Unlock()
	if c.writeTimer != nil {
		c.writeTimer.Stop()
		c.writeTimer = nil
	}
	if c.ctx.Err() != nil {
		return nil
	}
	if c.writeContext.Err() != nil {
		c.writeContext, c.writeCancel = context.WithCancelCause(c.ctx)
	}
	if t.IsZero() {
		return nil
	}
	remaining := time.Until(t)
	if remaining <= 0 {
		c.writeCancel(context.DeadlineExceeded)
		return nil
	}
	var timer *time.Timer
	timer = time.AfterFunc(remaining, func() {
		c.writeMu.Lock()
		defer c.writeMu.Unlock()
		if c.writeTimer == timer {
			c.writeTimer = nil
			c.writeCancel(context.DeadlineExceeded)
		}
	})
	c.writeTimer = timer
	return nil
}

func osDeadlineErr(op string) error {
	return &net.OpError{Op: op, Net: "webrtc", Err: deadlineExceededErr{}}
}

type deadlineExceededErr struct{}

func (deadlineExceededErr) Error() string   { return "i/o timeout" }
func (deadlineExceededErr) Timeout() bool   { return true }
func (deadlineExceededErr) Temporary() bool { return true }

// JoinerStreamBridge accepts local Xray TCP connections on a pre-bound listener and opens
// authenticated mTLS streams to LogicalServiceXrayV1 over a Telemost DataTunnel.
type JoinerStreamBridge struct {
	tunMu       sync.RWMutex
	tun         tunnel.DataTunnel
	clientTLS   *tls.Config
	onConfigAck func()
	onLost      func(reason string)

	ln      net.Listener
	nextID  atomic.Uint32
	streams sync.Map // uint32 -> *joinerPendingStream
	closed  atomic.Bool
	wg      sync.WaitGroup
}

type joinerPendingStream struct {
	stream *tunnelStreamConn
	openCh chan error
}

// NewJoinerStreamBridge creates a joiner bridge over a pre-bound loopback listener (no close/rebind race).
func NewJoinerStreamBridge(
	ln net.Listener,
	tun tunnel.DataTunnel,
	clientTLS *tls.Config,
	onConfigAck func(),
	onLost func(reason string),
) *JoinerStreamBridge {
	return newJoinerStreamBridge(ln, tun, clientTLS, onConfigAck, onLost, nil)
}

func newJoinerStreamBridge(
	ln net.Listener,
	tun tunnel.DataTunnel,
	clientTLS *tls.Config,
	onConfigAck func(),
	onLost func(reason string),
	onRecovery func([]byte),
) *JoinerStreamBridge {
	b := &JoinerStreamBridge{
		tun:         tun,
		clientTLS:   clientTLS,
		onConfigAck: onConfigAck,
		onLost:      onLost,
		ln:          ln,
	}
	configureServiceFrames(tun)
	tun.SetOnData(b.handleData)
	tun.SetOnClose(b.handleTunnelClose)
	if carrier, ok := tun.(recovery.Carrier); ok && onRecovery != nil {
		carrier.SetOnRawData(func(data []byte) {
			tunnel.DecodeFrames(data, func(connID uint32, msgType byte, payload []byte) {
				if connID == tunnel.ControlConnID && msgType == tunnel.MsgUDPReply {
					onRecovery(payload)
				}
			})
		})
	}
	return b
}

// Serve accepts local Xray connections until Close or listener error.
func (b *JoinerStreamBridge) Serve() {
	b.wg.Add(1)
	b.serve()
}

// startServing registers the loop before the caller releases lifecycle ownership.
func (b *JoinerStreamBridge) startServing() {
	b.wg.Add(1)
	go b.serve()
}

func (b *JoinerStreamBridge) serve() {
	defer b.wg.Done()
	for {
		conn, err := b.ln.Accept()
		if err != nil {
			return
		}
		if b.closed.Load() {
			_ = conn.Close()
			return
		}
		b.wg.Add(1)
		go func(c net.Conn) {
			defer b.wg.Done()
			b.handleLocalConn(c)
		}(conn)
	}
}

// Close deterministically closes the listener, active mTLS streams, and waits for goroutines.
func (b *JoinerStreamBridge) Close() {
	if !b.closed.CompareAndSwap(false, true) {
		return
	}
	if b.ln != nil {
		_ = b.ln.Close()
	}
	b.closeAllStreams()
	b.wg.Wait()
}

func (b *JoinerStreamBridge) closeAllStreams() {
	b.streams.Range(func(k, v any) bool {
		if ps, ok := v.(*joinerPendingStream); ok {
			ps.stream.closeLocal()
		}
		b.streams.Delete(k)
		return true
	})
}

func (b *JoinerStreamBridge) handleTunnelClose() {
	b.closeAllStreams()
	if b.closed.CompareAndSwap(false, true) {
		if b.ln != nil {
			_ = b.ln.Close()
		}
		if b.onLost != nil {
			b.onLost("WebRTC tunnel closed")
		}
	}
}

func (b *JoinerStreamBridge) send(connID uint32, msgType byte, payload []byte) {
	_ = b.sendContext(context.Background(), connID, msgType, payload)
}

func (b *JoinerStreamBridge) sendContext(ctx context.Context, connID uint32, msgType byte, payload []byte) error {
	b.tunMu.RLock()
	tun := b.tun
	b.tunMu.RUnlock()
	return sendCarrierFrame(ctx, tun, tunnel.EncodeFrame(connID, msgType, payload))
}

func (b *JoinerStreamBridge) handleData(data []byte) {
	tunnel.DecodeFrames(data, func(connID uint32, msgType byte, payload []byte) {
		if connID == tunnel.ControlConnID && msgType == tunnel.MsgConfigAck {
			if b.onConfigAck != nil {
				b.onConfigAck()
			}
			return
		}
		v, ok := b.streams.Load(connID)
		if !ok {
			return
		}
		ps := v.(*joinerPendingStream)
		switch msgType {
		case msgServiceOK:
			select {
			case ps.openCh <- nil:
			default:
			}
		case msgServiceErr:
			select {
			case ps.openCh <- errors.New(string(payload)):
			default:
			}
		case msgServiceData:
			ps.stream.pushData(payload)
		case msgServiceClose:
			ps.stream.closePeer()
			b.streams.Delete(connID)
		}
	})
}

func (b *JoinerStreamBridge) handleLocalConn(localConn net.Conn) {
	defer localConn.Close()
	id := b.nextID.Add(1)
	stream := newTunnelStreamConn(id, b.sendContext)
	ps := &joinerPendingStream{stream: stream, openCh: make(chan error, 1)}
	b.streams.Store(id, ps)
	defer func() {
		_ = stream.Close()
		b.streams.Delete(id)
	}()

	b.send(id, msgServiceOpen, []byte(LogicalServiceXrayV1))

	timer := time.NewTimer(streamHandshakeTimeout)
	select {
	case err := <-ps.openCh:
		timer.Stop()
		if err != nil {
			return
		}
	case <-timer.C:
		return
	case <-stream.ctx.Done():
		timer.Stop()
		return
	}

	tlsConn := tls.Client(stream, b.clientTLS)
	_ = tlsConn.SetDeadline(time.Now().Add(streamHandshakeTimeout))
	if err := tlsConn.Handshake(); err != nil {
		_ = tlsConn.Close()
		return
	}
	_ = tlsConn.SetDeadline(time.Time{})
	defer tlsConn.Close()

	pipeBidirectional(localConn, tlsConn)
}

// Configure KCP stream handling when the carrier exposes frame classification.
func configureServiceFrames(carrier tunnel.DataTunnel) {
	if configurable, ok := carrier.(interface{ SetStreamFrameTypes(byte, byte) }); ok {
		configurable.SetStreamFrameTypes(msgServiceData, msgServiceClose)
	}
}

func sendCarrierFrame(ctx context.Context, carrier tunnel.DataTunnel, frame []byte) error {
	if carrier == nil {
		return net.ErrClosed
	}
	if contextual, ok := carrier.(interface {
		SendDataContext(context.Context, []byte) error
	}); ok {
		return contextual.SendDataContext(ctx, frame)
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	carrier.SendData(frame)
	return nil
}

// CreatorStreamHandler replaces stock RelayBridge on the Telemost creator:
// it accepts ONLY LogicalServiceXrayV1 streams, enforces mTLS + ACL, and dials one fixed local backend.
type CreatorStreamHandler struct {
	stateMu            sync.Mutex
	closed             bool
	rotating           bool
	doneCh             chan struct{}
	tun                tunnel.DataTunnel
	onConfig           func(fps, batch, trackCount int)
	onBackendConnected func()

	serverTLS        *tls.Config
	backendAddr      string
	handshakeTimeout time.Duration
	dialBackend      func(addr string) (net.Conn, error)
	recovery         *recovery.Server

	streams sync.Map // uint32 -> *tunnelStreamConn
	wg      sync.WaitGroup
}

// NewCreatorStreamHandler creates a restricted creator stream handler with zero generic dial capability.
func NewCreatorStreamHandler(
	tun tunnel.DataTunnel,
	serverTLS *tls.Config,
	backendAddr string,
	onConfig func(fps, batch, trackCount int),
) *CreatorStreamHandler {
	return NewCreatorStreamHandlerWithCallbacks(tun, serverTLS, backendAddr, onConfig, nil)
}

func NewCreatorStreamHandlerWithCallbacks(
	tun tunnel.DataTunnel,
	serverTLS *tls.Config,
	backendAddr string,
	onConfig func(fps, batch, trackCount int),
	onBackendConnected func(),
) *CreatorStreamHandler {
	h := &CreatorStreamHandler{
		doneCh:             make(chan struct{}),
		tun:                tun,
		onConfig:           onConfig,
		onBackendConnected: onBackendConnected,
		serverTLS:          serverTLS,
		backendAddr:        backendAddr,
		handshakeTimeout:   streamHandshakeTimeout,
		dialBackend: func(addr string) (net.Conn, error) {
			return net.DialTimeout("tcp", addr, 10*time.Second)
		},
	}
	carrier, recoverable := tun.(recovery.Carrier)
	if recoverable && serverTLS != nil && len(serverTLS.Certificates) != 0 {
		if signer, ok := serverTLS.Certificates[0].PrivateKey.(crypto.Signer); ok {
			h.recovery, _ = recovery.NewServer(signer)
		}
	}
	configureServiceFrames(tun)
	tun.SetOnData(h.handleData)
	tun.SetOnClose(h.Reset)
	if h.recovery != nil {
		carrier.SetOnRawData(h.handleRaw)
	}
	return h
}

func (h *CreatorStreamHandler) isClosed() bool {
	h.stateMu.Lock()
	c := h.closed
	h.stateMu.Unlock()
	return c
}

func (h *CreatorStreamHandler) tryStartStream(connID uint32) bool {
	h.stateMu.Lock()
	if h.closed || h.rotating {
		h.stateMu.Unlock()
		return false
	}
	stream := newTunnelStreamConn(connID, h.sendContext)
	if _, loaded := h.streams.LoadOrStore(connID, stream); loaded {
		h.stateMu.Unlock()
		stream.closeLocal()
		h.send(connID, msgServiceErr, []byte("duplicate stream id"))
		return false
	}
	h.wg.Add(1)
	h.stateMu.Unlock()

	go func() {
		defer h.wg.Done()
		h.acceptServiceStream(stream)
	}()
	return true
}

func (h *CreatorStreamHandler) notifyBackendConnected() {
	h.stateMu.Lock()
	if h.closed {
		h.stateMu.Unlock()
		return
	}
	cb := h.onBackendConnected
	h.stateMu.Unlock()
	if cb != nil {
		cb()
	}
}

// Close deterministically stops accepting streams, detaches tunnel callbacks, closes active streams,
// and waits for all active stream goroutines to exit. Concurrent Close callers wait for the same completion.
func (h *CreatorStreamHandler) Close() {
	h.stateMu.Lock()
	if h.closed {
		done := h.doneCh
		h.stateMu.Unlock()
		if done != nil {
			<-done
		}
		return
	}
	h.closed = true
	tun := h.tun
	h.tun = nil
	h.onConfig = nil
	h.onBackendConnected = nil
	done := h.doneCh
	h.stateMu.Unlock()

	if tun != nil {
		tun.SetOnData(nil)
		tun.SetOnClose(nil)
		if carrier, ok := tun.(recovery.Carrier); ok {
			carrier.SetOnRawData(nil)
		}
	}
	h.Reset()
	h.wg.Wait()
	if done != nil {
		close(done)
	}
}

// Reset closes all active streams (e.g. on peer reconnect).
func (h *CreatorStreamHandler) Reset() {
	h.streams.Range(func(k, v any) bool {
		if st, ok := v.(*tunnelStreamConn); ok {
			st.closeLocal()
		}
		h.streams.CompareAndDelete(k, v)
		return true
	})
}

func (h *CreatorStreamHandler) rotateConversation(base uint32) bool {
	h.stateMu.Lock()
	carrier, ok := h.tun.(recovery.Carrier)
	if h.closed || !ok {
		h.stateMu.Unlock()
		return false
	}
	h.rotating = true
	h.stateMu.Unlock()

	// Close streams before changing KCP. This wakes a reliable callback waiting
	// for space in an old stream's receive queue and fences its writer.
	h.Reset()
	installed := carrier.RotateConversation(base)

	h.stateMu.Lock()
	h.rotating = false
	h.stateMu.Unlock()
	return installed
}

func (h *CreatorStreamHandler) send(connID uint32, msgType byte, payload []byte) {
	_ = h.sendContext(context.Background(), connID, msgType, payload)
}

func (h *CreatorStreamHandler) sendContext(ctx context.Context, connID uint32, msgType byte, payload []byte) error {
	h.stateMu.Lock()
	if h.closed || h.tun == nil {
		h.stateMu.Unlock()
		return net.ErrClosed
	}
	tun := h.tun
	h.stateMu.Unlock()
	return sendCarrierFrame(ctx, tun, tunnel.EncodeFrame(connID, msgType, payload))
}

func (h *CreatorStreamHandler) handleRaw(data []byte) {
	if h.isClosed() {
		return
	}
	tunnel.DecodeFrames(data, func(connID uint32, msgType byte, payload []byte) {
		if connID == tunnel.ControlConnID && msgType == tunnel.MsgUDP && recovery.IsFrame(payload) {
			if h.recovery != nil {
				if reply := h.recovery.Receive(payload, time.Now(), h.rotateConversation); len(reply) != 0 {
					h.send(tunnel.ControlConnID, tunnel.MsgUDPReply, reply)
				}
			}
			return
		}
		if msgType == tunnel.MsgUDP || msgType == tunnel.MsgConnect {
			h.send(connID, tunnel.MsgConnectErr, []byte("generic dial disabled"))
			h.send(connID, msgServiceErr, []byte("generic dial disabled"))
		}
	})
}

func (h *CreatorStreamHandler) handleData(data []byte) {
	if h.isClosed() {
		return
	}
	tunnel.DecodeFrames(data, func(connID uint32, msgType byte, payload []byte) {
		if connID == tunnel.ControlConnID && msgType == tunnel.MsgConfig {
			fps, batch, trackCount, ok := tunnel.DecodeVP8Config(payload)
			if !ok {
				return
			}
			h.stateMu.Lock()
			if h.closed {
				h.stateMu.Unlock()
				return
			}
			tun := h.tun
			onCfg := h.onConfig
			h.stateMu.Unlock()
			if tun != nil {
				tun.Reconfigure(fps, batch)
			}
			h.send(tunnel.ControlConnID, tunnel.MsgConfigAck, nil)
			if onCfg != nil && !h.isClosed() {
				onCfg(fps, batch, trackCount)
			}
			return
		}

		switch msgType {
		case msgServiceOpen:
			service := string(payload)
			if service != LogicalServiceXrayV1 {
				h.send(connID, msgServiceErr, []byte("forbidden service"))
				return
			}
			_ = h.tryStartStream(connID)
		case tunnel.MsgConnect, tunnel.MsgUDP:
			// Reject stock generic SOCKS dial attempts before touching any backend.
			h.send(connID, tunnel.MsgConnectErr, []byte("generic dial disabled"))
			h.send(connID, msgServiceErr, []byte("generic dial disabled"))
		case msgServiceData:
			if h.isClosed() {
				return
			}
			if v, ok := h.streams.Load(connID); ok {
				v.(*tunnelStreamConn).pushData(payload)
			}
		case msgServiceClose:
			if v, ok := h.streams.LoadAndDelete(connID); ok {
				v.(*tunnelStreamConn).closePeer()
			}
		}
	})
}

func (h *CreatorStreamHandler) acceptServiceStream(stream *tunnelStreamConn) {
	connID := stream.id
	defer func() {
		_ = stream.Close()
		h.streams.CompareAndDelete(connID, stream)
	}()
	if h.isClosed() {
		return
	}

	if h.sendContext(stream.ctx, connID, msgServiceOK, nil) != nil {
		return
	}
	if !stream.waitForFirstData(h.handshakeTimeout) {
		return
	}

	tlsConn := tls.Server(stream, h.serverTLS)
	_ = tlsConn.SetDeadline(time.Now().Add(h.handshakeTimeout))
	if err := tlsConn.Handshake(); err != nil {
		_ = tlsConn.Close()
		return
	}
	_ = tlsConn.SetDeadline(time.Time{})
	defer tlsConn.Close()
	if h.recovery != nil {
		peers := tlsConn.ConnectionState().PeerCertificates
		if len(peers) != 0 {
			h.recovery.RememberPeer(peers[0], func() bool { return stream.ctx.Err() == nil })
		}
	}
	if stream.ctx.Err() != nil {
		return
	}

	// Only after mTLS + ACL verification passes do we open the single fixed local backend.
	backend, err := h.dialBackend(h.backendAddr)
	if err != nil {
		return
	}
	defer backend.Close()
	h.notifyBackendConnected()

	pipeBidirectional(tlsConn, backend)
}

func pipeBidirectional(a, b io.ReadWriteCloser) {
	var once sync.Once
	closeBoth := func() {
		once.Do(func() {
			_ = a.Close()
			_ = b.Close()
		})
	}
	var wg sync.WaitGroup
	wg.Add(2)
	copyOne := func(dst, src io.ReadWriteCloser) {
		defer wg.Done()
		buf := make([]byte, streamReadChunkSize)
		_, _ = io.CopyBuffer(dst, src, buf)
		closeBoth()
	}
	go copyOne(b, a)
	go copyOne(a, b)
	wg.Wait()
	closeBoth()
}
