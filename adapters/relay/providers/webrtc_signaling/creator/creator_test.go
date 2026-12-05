package creator

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/json"
	"encoding/pem"
	"errors"
	"io"
	"log/slog"
	"math/big"
	"net"
	"net/url"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"fracture.local/relay/netenv"
	"fracture.local/relay/providers/webrtc_signaling"
	"whitelist-bypass/relay/tunnel"
)

type creatorPKI struct {
	caPEM       string
	creatorCert tls.Certificate
	creatorSPKI string
	clientCert  tls.Certificate
}

func newCreatorPKI(t *testing.T) creatorPKI {
	t.Helper()
	caKey, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	caTmpl := &x509.Certificate{
		SerialNumber:          big.NewInt(1),
		Subject:               pkix.Name{CommonName: "Fracture Test CA"},
		NotBefore:             time.Now().Add(-time.Hour),
		NotAfter:              time.Now().Add(24 * time.Hour),
		KeyUsage:              x509.KeyUsageCertSign | x509.KeyUsageCRLSign,
		BasicConstraintsValid: true,
		IsCA:                  true,
	}
	caDER, err := x509.CreateCertificate(rand.Reader, caTmpl, caTmpl, &caKey.PublicKey, caKey)
	if err != nil {
		t.Fatal(err)
	}
	caCert, _ := x509.ParseCertificate(caDER)
	caPEM := string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: caDER}))

	issue := func(serial int64, cn string, issuer *x509.Certificate, signer *ecdsa.PrivateKey, eku x509.ExtKeyUsage) (tls.Certificate, string) {
		k, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
		tmpl := &x509.Certificate{
			SerialNumber: big.NewInt(serial),
			Subject:      pkix.Name{CommonName: cn},
			NotBefore:    time.Now().Add(-time.Hour),
			NotAfter:     time.Now().Add(24 * time.Hour),
			KeyUsage:     x509.KeyUsageDigitalSignature,
			ExtKeyUsage:  []x509.ExtKeyUsage{eku},
		}
		if issuer == nil {
			issuer = tmpl
			signer = k
		}
		der, err := x509.CreateCertificate(rand.Reader, tmpl, issuer, &k.PublicKey, signer)
		if err != nil {
			t.Fatal(err)
		}
		cert, _ := x509.ParseCertificate(der)
		keyDER, _ := x509.MarshalECPrivateKey(k)
		cPEM := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})
		kPEM := pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: keyDER})
		tc, err := tls.X509KeyPair(cPEM, kPEM)
		if err != nil {
			t.Fatal(err)
		}
		tc.Leaf = cert
		return tc, webrtcsignaling.SPKISHA256(cert)
	}

	creatorCert, creatorSPKI := issue(10, "creator", nil, nil, x509.ExtKeyUsageServerAuth)
	clientCert, _ := issue(20, "client-ok", caCert, caKey, x509.ExtKeyUsageClientAuth)
	return creatorPKI{
		caPEM:       caPEM,
		creatorCert: creatorCert,
		creatorSPKI: creatorSPKI,
		clientCert:  clientCert,
	}
}

type memTunnel struct {
	peer   *memTunnel
	sendCh chan []byte
	mu     sync.Mutex
	onData func([]byte)
}

func newPairedTunnels() (*memTunnel, *memTunnel) {
	a := &memTunnel{sendCh: make(chan []byte, 1024)}
	b := &memTunnel{sendCh: make(chan []byte, 1024)}
	a.peer = b
	b.peer = a
	pump := func(dst *memTunnel) {
		for pkt := range dst.sendCh {
			dst.mu.Lock()
			cb := dst.onData
			dst.mu.Unlock()
			if cb != nil {
				cb(pkt)
			}
		}
	}
	go pump(a)
	go pump(b)
	return a, b
}

func (m *memTunnel) SendData(data []byte) {
	cp := append([]byte(nil), data...)
	m.peer.sendCh <- cp
}

func (m *memTunnel) SetOnData(fn func([]byte)) {
	m.mu.Lock()
	m.onData = fn
	m.mu.Unlock()
}

func (m *memTunnel) SetOnClose(_ func())  {}
func (m *memTunnel) Reconfigure(_, _ int) {}

func TestCreatorErrorRedactsRoomURIAndSecrets(t *testing.T) {
	const roomURI = "https://telemost.yandex.ru/j/super-secret-room-id-987654"
	const cookieSecret = "Session_id=super-secret-cookie-value"

	rawURL := "https://cloud-api.yandex.ru/telemost_front/v2/telemost/conferences/" + url.QueryEscape(roomURI) + "/connection"
	urlErr := &url.Error{Op: "Get", URL: rawURL, Err: errors.New("dial error for " + roomURI + " with " + cookieSecret)}

	sanitized := redactCreatorError(urlErr, roomURI, cookieSecret)
	if sanitized == nil {
		t.Fatal("expected sanitized error")
	}
	for _, secret := range []string{roomURI, url.QueryEscape(roomURI), "super-secret-room-id-987654", cookieSecret} {
		if strings.Contains(sanitized.Error(), secret) {
			t.Fatalf("creator error leaked secret %q: %s", secret, sanitized.Error())
		}
	}

	err := RunCreator(context.Background(), CreatorConfig{
		BackendAddr:  "127.0.0.1:10443",
		RoomURI:      roomURI,
		CookieString: cookieSecret,
	}, nil)
	if err == nil {
		t.Fatal("expected Validate error")
	}
	if strings.Contains(err.Error(), "super-secret-room-id-987654") || strings.Contains(err.Error(), cookieSecret) {
		t.Fatalf("RunCreator error leaked secrets: %s", err.Error())
	}
}

func TestCreatorSignalingParityAndAdmissionFilter(t *testing.T) {
	r := &creatorRunner{
		cfg: CreatorConfig{
			AllowedDisplayNames: []string{"AllowedJoiner"},
			EnforceSinglePeer:   true,
		},
		connInfo: &creatorConnInfo{
			peerID: "creator-self",
		},
		peers:    make(map[string]string),
		seenPids: make(map[string]bool),
	}

	if !r.isAllowedDisplayName("AllowedJoiner") || r.isAllowedDisplayName("Stranger") {
		t.Fatalf("waiting-room admission filter failed")
	}

	r.parseICEServersFromHello(map[string]any{
		"rtcConfiguration": map[string]any{
			"iceServers": []any{
				map[string]any{
					"urls":       []any{"turn:203.0.113.5:3478"},
					"username":   "u",
					"credential": "p",
				},
			},
		},
	})
	if len(r.connInfo.iceServers) != 1 || r.connInfo.iceServers[0].Username != "u" {
		t.Fatalf("expected parsed serverHello ICE servers, got %+v", r.connInfo.iceServers)
	}

	r.applyDescriptionEntry(map[string]any{
		"id":   "peer-1",
		"meta": map[string]any{"name": "AllowedJoiner"},
	})
	r.applyDescriptionEntry(map[string]any{
		"id":   "peer-2",
		"meta": map[string]any{"name": "AllowedJoiner"},
	})
	r.mu.Lock()
	_, hasP1 := r.peers["peer-1"]
	_, hasP2 := r.peers["peer-2"]
	r.mu.Unlock()
	if hasP1 || !hasP2 {
		t.Fatalf("expected opt-in 1:1 tracking to evict peer-1 and retain peer-2: p1=%v p2=%v", hasP1, hasP2)
	}
}

func TestCreatorGuestOnlyValidationAndNoModeration(t *testing.T) {
	pki := newCreatorPKI(t)
	certPEM := string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: pki.creatorCert.Certificate[0]}))
	keyDER, _ := x509.MarshalPKCS8PrivateKey(pki.creatorCert.PrivateKey)
	keyPEM := string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: keyDER}))

	validCfg := CreatorConfig{
		BackendAddr:        "127.0.0.1:10443",
		RoomURI:            "https://telemost.360.yandex.ru/j/00000000000000",
		CreatorCertPEM:     certPEM,
		CreatorKeyPEM:      keyPEM,
		ClientCAPEM:        pki.caPEM,
		GuestOnly:          true,
		MaxLifetimeSeconds: 300,
	}
	tlsCfg, cookieStr, err := validCfg.Validate()
	if err != nil {
		t.Fatalf("expected guest_only valid config, got %v", err)
	}
	if tlsCfg == nil || tlsCfg.ClientAuth != tls.RequireAnyClientCert || cookieStr != "" {
		t.Fatalf("unexpected guest_only validation output: tls=%v cookie=%q", tlsCfg != nil, cookieStr)
	}

	badCases := []struct {
		name string
		mut  func(c *CreatorConfig)
	}{
		{"lookalike_host", func(c *CreatorConfig) { c.RoomURI = "https://telemost.360.yandex.ru.evil.example/j/secret" }},
		{"empty_room_uri", func(c *CreatorConfig) { c.RoomURI = "" }},
		{"missing_mtls_acl", func(c *CreatorConfig) { c.ClientCAPEM = ""; c.AllowedClientSPKIs = nil }},
		{"non_loopback_backend", func(c *CreatorConfig) { c.BackendAddr = "203.0.113.10:10443" }},
		{"single_peer_forbidden", func(c *CreatorConfig) { c.EnforceSinglePeer = true }},
	}
	for _, tc := range badCases {
		c := validCfg
		tc.mut(&c)
		if _, _, err := c.Validate(); err == nil {
			t.Fatalf("guest_only case %s expected validation error", tc.name)
		}
	}

	t.Run("silent_audio_requires_guest_mode", func(t *testing.T) {
		cfg := validCfg
		cfg.GuestOnly = false
		cfg.CookieString = "Session_id=test"
		cfg.PublishSilentAudio = true

		_, _, err := cfg.Validate()

		if err == nil || !strings.Contains(err.Error(), "publish_silent_audio") {
			t.Fatalf("expected the silent audio option to require guest mode, got %v", err)
		}
	})

	r := &creatorRunner{
		cfg:      validCfg,
		connInfo: &creatorConnInfo{peerID: "creator-self"},
		peers:    make(map[string]string),
		seenPids: make(map[string]bool),
	}
	r.applyDescriptionEntry(map[string]any{"id": "peer-a", "meta": map[string]any{"name": "Host"}})
	r.applyDescriptionEntry(map[string]any{"id": "peer-b", "meta": map[string]any{"name": "Joiner"}})
	r.mu.Lock()
	count := len(r.peers)
	r.mu.Unlock()
	if count != 2 {
		t.Fatalf("expected guest_only runner to retain all %d peers without moderation eviction, got %d", 2, count)
	}
}

type fakeGuestJoiner struct {
	markAcked   atomic.Bool
	closed      atomic.Bool
	onConnected func(tunnel.DataTunnel)
	logFn       func(string, ...any)
	status      *joinerStatus
	runStarted  chan struct{}
	paramsJSON  string
	releaseRun  chan struct{}
	failErr     error
}

func (f *fakeGuestJoiner) MarkConfigAcked() { f.markAcked.Store(true) }
func (f *fakeGuestJoiner) Close()           { f.closed.Store(true) }
func (f *fakeGuestJoiner) RunWithContext(ctx context.Context, paramsJSON string) {
	f.paramsJSON = paramsJSON
	if f.runStarted != nil {
		close(f.runStarted)
	}
	if f.failErr != nil {
		f.status.EmitStatusError(f.failErr.Error())
		return
	}
	if f.logFn != nil {
		f.logFn("telemost-joiner: link=%s name=%s", "https://telemost.360.yandex.ru/j/secret-guest-room", "Joiner")
		f.logFn("telemost-joiner: ws connected")
	}
	if f.onConnected != nil {
		a, _ := newPairedTunnels()
		f.onConnected(a)
	}
	<-ctx.Done()
	if f.releaseRun != nil {
		<-f.releaseRun
	}
	if f.logFn != nil {
		f.logFn("telemost-joiner: === VP8 TUNNEL CONNECTED ===")
	}
	if f.onConnected != nil {
		b, _ := newPairedTunnels()
		f.onConnected(b)
	}
}

type syncBuffer struct {
	mu  sync.Mutex
	buf bytes.Buffer
}

func (s *syncBuffer) Write(p []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.buf.Write(p)
}

func (s *syncBuffer) String() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.buf.String()
}

func (s *syncBuffer) Reset() {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.buf.Reset()
}

func TestGuestCreatorPublishesSilentAudioOnlyWhenConfigured(t *testing.T) {
	for _, scenario := range []struct {
		name    string
		config  string
		publish bool
	}{
		{name: "previous_config", config: `{"guest_only":true}`},
		{name: "enabled", config: `{"guest_only":true,"publish_silent_audio":true}`, publish: true},
		{name: "disabled", config: `{"guest_only":true,"publish_silent_audio":false}`},
	} {
		t.Run(scenario.name, func(t *testing.T) {
			var cfg CreatorConfig
			if err := json.Unmarshal([]byte(scenario.config), &cfg); err != nil {
				t.Fatal(err)
			}
			guest := &fakeGuestJoiner{failErr: errors.New("end test after reading guest settings")}
			logger := slog.New(slog.NewTextHandler(io.Discard, nil))
			factory := func(_ context.Context, _ *netenv.Env, status *joinerStatus,
				_ func(string, ...any), _ func(tunnel.DataTunnel)) guestJoiner {
				guest.status = status
				return guest
			}

			_ = runGuestCreatorWithFactory(context.Background(), cfg, nil, logger, factory)

			var settings struct {
				PublishSilentAudio bool `json:"publishSilentAudio"`
			}
			if err := json.Unmarshal([]byte(guest.paramsJSON), &settings); err != nil {
				t.Fatalf("guest received invalid settings: %v", err)
			}
			if settings.PublishSilentAudio != scenario.publish {
				t.Errorf("guest audio publication = %t, want %t", settings.PublishSilentAudio, scenario.publish)
			}
		})
	}
}

func TestRunGuestCreatorLifecycleRedactionAndDeterministicStop(t *testing.T) {
	pki := newCreatorPKI(t)
	certPEM := string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: pki.creatorCert.Certificate[0]}))
	keyDER, _ := x509.MarshalPKCS8PrivateKey(pki.creatorCert.PrivateKey)
	keyPEM := string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: keyDER}))

	const roomSecret = "https://telemost.360.yandex.ru/j/secret-guest-room-xyz"
	cfg := CreatorConfig{
		BackendAddr:    "127.0.0.1:10443",
		RoomURI:        roomSecret,
		CreatorCertPEM: certPEM,
		CreatorKeyPEM:  keyPEM,
		ClientCAPEM:    pki.caPEM,
		GuestOnly:      true,
	}
	serverTLS, _, err := cfg.Validate()
	if err != nil {
		t.Fatalf("cfg.Validate: %v", err)
	}

	var logBuf syncBuffer
	logger := slog.New(slog.NewTextHandler(&logBuf, nil))

	t.Run("mark_config_acked_teardown_waits_and_suppresses_late_callbacks", func(t *testing.T) {
		logBuf.Reset()
		ctx, cancel := context.WithCancel(context.Background())
		fg := &fakeGuestJoiner{
			runStarted: make(chan struct{}),
			releaseRun: make(chan struct{}),
		}
		doneCh := make(chan error, 1)
		go func() {
			doneCh <- runGuestCreatorWithFactory(ctx, cfg, serverTLS, logger, func(
				_ context.Context,
				_ *netenv.Env,
				st *joinerStatus,
				logFn func(string, ...any),
				onConn func(tunnel.DataTunnel),
			) guestJoiner {
				fg.status = st
				fg.logFn = logFn
				fg.onConnected = onConn
				return fg
			})
		}()

		<-fg.runStarted
		if !fg.markAcked.Load() {
			t.Error("expected MarkConfigAcked called before RunWithContext")
		}
		var pacing struct {
			FPS   int `json:"vp8Fps"`
			Batch int `json:"vp8Batch"`
		}
		if err := json.Unmarshal([]byte(fg.paramsJSON), &pacing); err != nil {
			t.Error("guest creator supplied invalid media settings")
		} else if pacing.FPS != 24 || pacing.Batch != 1 {
			t.Errorf("guest creator must pace media at one frame per tick at 24 fps; got %d fps and batch %d",
				pacing.FPS, pacing.Batch)
		}
		cancel()

		select {
		case err := <-doneCh:
			t.Fatalf("returned early before RunWithContext exited: %v", err)
		case <-time.After(40 * time.Millisecond):
		}
		close(fg.releaseRun)

		select {
		case err := <-doneCh:
			if err != nil {
				t.Fatalf("expected nil return on ctx cancel, got %v", err)
			}
		case <-time.After(2 * time.Second):
			t.Fatal("timed out waiting for runGuestCreator shutdown")
		}
		if !fg.closed.Load() {
			t.Fatal("expected guest.Close() invoked on shutdown")
		}
		logged := logBuf.String()
		if strings.Contains(logged, "secret-guest-room") || strings.Contains(logged, "telemost.360.yandex.ru") {
			t.Fatalf("guest creator logs leaked room secret: %s", logged)
		}
		if strings.Contains(logged, "media tunnel connected") {
			t.Fatalf("late post-stop callback logged after shutdown: %s", logged)
		}
	})

	t.Run("startup_error_redacts_room_uri_and_closes_cleanly", func(t *testing.T) {
		fg := &fakeGuestJoiner{
			failErr: errors.New("get connection status 404 for " + roomSecret),
		}
		err := runGuestCreatorWithFactory(context.Background(), cfg, serverTLS, logger, func(
			_ context.Context,
			_ *netenv.Env,
			st *joinerStatus,
			_ func(string, ...any),
			_ func(tunnel.DataTunnel),
		) guestJoiner {
			fg.status = st
			return fg
		})
		if err == nil {
			t.Fatal("expected startup error")
		}
		if strings.Contains(err.Error(), "secret-guest-room-xyz") {
			t.Fatalf("guest creator error leaked room URI: %s", err.Error())
		}
		if !fg.closed.Load() {
			t.Fatal("expected guest.Close() invoked on startup error")
		}
	})

	t.Run("stream_handler_close_ignores_frames_and_stops_cleanly", func(t *testing.T) {
		jt, ct := newPairedTunnels()
		var cfgCalls atomic.Int32
		h := webrtcsignaling.NewCreatorStreamHandler(ct, serverTLS, "127.0.0.1:10443", func(_, _, _ int) {
			cfgCalls.Add(1)
		})
		jt.SendData(tunnel.EncodeVP8Config(24, 30, 1))
		deadline := time.Now().Add(2 * time.Second)
		for cfgCalls.Load() == 0 && time.Now().Before(deadline) {
			time.Sleep(5 * time.Millisecond)
		}
		if cfgCalls.Load() != 1 {
			t.Fatalf("expected 1 onConfig callback before Close, got %d", cfgCalls.Load())
		}

		h.Close()
		h.Close()
		jt.SendData(tunnel.EncodeVP8Config(24, 30, 1))
		time.Sleep(30 * time.Millisecond)
		if cfgCalls.Load() != 1 {
			t.Fatalf("onConfig fired after Close(): %d", cfgCalls.Load())
		}
	})

	t.Run("no_pre_mtls_backend_dial_and_stage_ordering", func(t *testing.T) {
		var backendAccepts atomic.Int32
		backendLn, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		defer backendLn.Close()
		go func() {
			for {
				c, err := backendLn.Accept()
				if err != nil {
					return
				}
				backendAccepts.Add(1)
				go func(conn net.Conn) {
					defer conn.Close()
					_, _ = io.Copy(conn, conn)
				}(c)
			}
		}()

		readyCfg := cfg
		readyCfg.BackendAddr = backendLn.Addr().String()
		var readyBuf syncBuffer
		readyLogger := slog.New(slog.NewTextHandler(&readyBuf, nil))

		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()

		jt, ct := newPairedTunnels()
		attached := make(chan struct{})
		runDone := make(chan error, 1)
		fg := &fakeGuestJoiner{runStarted: make(chan struct{}), releaseRun: make(chan struct{})}
		go func() {
			runDone <- runGuestCreatorWithFactory(ctx, readyCfg, serverTLS, readyLogger, func(
				c context.Context,
				_ *netenv.Env,
				st *joinerStatus,
				logFn func(string, ...any),
				onConn func(tunnel.DataTunnel),
			) guestJoiner {
				fg.status = st
				fg.logFn = logFn
				fg.onConnected = func(_ tunnel.DataTunnel) {
					onConn(ct)
					select {
					case <-attached:
					default:
						close(attached)
					}
				}
				return fg
			})
		}()

		<-attached

		clientTLS, err := webrtcsignaling.ClientTLSConfig(pki.clientCert, pki.creatorSPKI)
		if err != nil {
			t.Fatal(err)
		}
		jbLn, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		var ackCount atomic.Int32
		jb := webrtcsignaling.NewJoinerStreamBridge(jbLn, jt, clientTLS, func() { ackCount.Add(1) }, nil)
		go jb.Serve()
		defer jb.Close()

		jt.SendData(tunnel.EncodeVP8Config(24, 30, 1))
		jt.SendData(tunnel.EncodeVP8Config(24, 30, 1))
		deadline := time.Now().Add(2 * time.Second)
		for (!strings.Contains(readyBuf.String(), "phase=config_ack") || ackCount.Load() == 0) && time.Now().Before(deadline) {
			time.Sleep(10 * time.Millisecond)
		}

		if backendAccepts.Load() != 0 {
			t.Fatalf("MsgConfig triggered pre-mTLS backend dial: accepts=%d", backendAccepts.Load())
		}
		preMTLSLog := readyBuf.String()
		if !strings.Contains(preMTLSLog, "phase=negotiated") || !strings.Contains(preMTLSLog, "phase=config_ack") {
			t.Fatalf("expected negotiated and config_ack stages before mTLS, got: %s", preMTLSLog)
		}
		if strings.Contains(preMTLSLog, "egress_ready") || strings.Contains(preMTLSLog, "backend_connected") {
			t.Fatalf("disallowed readiness stage logged before mTLS: %s", preMTLSLog)
		}

		c, err := net.Dial("tcp", jbLn.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		if _, err := c.Write([]byte("ping")); err != nil {
			t.Fatal(err)
		}
		buf := make([]byte, 4)
		_ = c.SetReadDeadline(time.Now().Add(2 * time.Second))
		if _, err := io.ReadFull(c, buf); err != nil {
			t.Fatalf("client mTLS echo failed: %v", err)
		}
		_ = c.Close()

		deadline = time.Now().Add(2 * time.Second)
		for !strings.Contains(readyBuf.String(), "phase=backend_connected") && time.Now().Before(deadline) {
			time.Sleep(10 * time.Millisecond)
		}
		if backendAccepts.Load() != 1 || !strings.Contains(readyBuf.String(), "phase=backend_connected") {
			t.Fatalf("expected backend_connected after mTLS dial, accepts=%d logs=%s", backendAccepts.Load(), readyBuf.String())
		}

		cancel()
		close(fg.releaseRun)
		if err := <-runDone; err != nil {
			t.Fatalf("unexpected exit err: %v", err)
		}
	})
}
