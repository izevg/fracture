package webrtcsignaling

import (
	"context"
	"crypto"
	"crypto/sha256"
	"crypto/tls"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"net/url"
	"os"
	"runtime"
	"strings"
	"sync"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"
	"fracture.local/relay/ports"
	"fracture.local/relay/providers/webrtc_signaling/recovery"

	"github.com/kulikov0/headless-client/webrtc"
	"whitelist-bypass/relay/pion"
	joiner "whitelist-bypass/relay/pion/headless-joiner-common"
	"whitelist-bypass/relay/tunnel"
)

// Provider implements ports.Provider for the Yandex Telemost SFU relay adapter.
type Provider struct {
	lifecycle ports.Lifecycle
}

// NewProvider returns an active Telemost SFU provider adapter.
func NewProvider() *Provider {
	return NewProviderWithLifecycle(ports.LifecycleActive)
}

// NewProviderWithLifecycle constructs a Telemost SFU provider with an explicit lifecycle state.
func NewProviderWithLifecycle(lifecycle ports.Lifecycle) *Provider {
	return &Provider{lifecycle: lifecycle}
}

func (p *Provider) ID() string                 { return ProviderID }
func (p *Provider) Lifecycle() ports.Lifecycle { return p.lifecycle }
func (p *Provider) Wires() []int               { return []int{WireVersionV1} }

func (p *Provider) ParseParams(wireVersion int, raw json.RawMessage) (any, *contract.TypedError) {
	return ParseParams(wireVersion, raw)
}

func (p *Provider) Start(
	leaseCtx context.Context,
	prepCtx context.Context,
	req *contract.Request,
	params any,
	env *netenv.Env,
	cb ports.Callbacks,
) (ports.Session, error) {
	parsed, ok := params.(*Parsed)
	if !ok || parsed == nil {
		return nil, &contract.TypedError{Kind: contract.ErrKindInvalidRequest, Reason: "missing WebRTC signaling parameters"}
	}
	return Start(leaseCtx, prepCtx, req, parsed, env, cb.OnReady, cb.OnLost)
}

// Keep the VP8 carrier at video cadence without bursts of back-to-back frames.
const (
	VideoFPS   = 24
	VideoBatch = 1
)

func init() {
	// Never emit TLS keylogs from third-party headless-client sync.Once initialization.
	_ = os.Unsetenv("SSLKEYLOGFILE")
}

// Session owns one active Telemost SFU joiner and its pre-bound loopback listener.
type Session struct {
	joiner  *joiner.TelemostHeadlessJoiner
	bridge  *JoinerStreamBridge
	ln      net.Listener
	port    int
	runDone chan struct{}

	mu       sync.Mutex
	stopOnce sync.Once
	cancel   context.CancelFunc
}

type joinerStatus struct {
	errCh   chan error
	errOnce sync.Once
}

func (s *joinerStatus) EmitStatus(_ string) {}
func (s *joinerStatus) EmitStatusError(msg string) {
	s.errOnce.Do(func() {
		s.errCh <- errors.New(msg)
	})
}

type pionConfigurer struct {
	ctx context.Context
	env *netenv.Env
}

func (p pionConfigurer) ConfigureSettingEngine(se *webrtc.SettingEngine) {
	se.SetNet(netenv.NewPionNet(p.ctx, p.env))
}

func encodeClientJoinParameters(roomURI, targetOS string) ([]byte, error) {
	return json.Marshal(struct {
		JoinLink           string `json:"joinLink"`
		DisplayName        string `json:"displayName"`
		VP8FPS             int    `json:"vp8Fps"`
		VP8Batch           int    `json:"vp8Batch"`
		Reliable           bool   `json:"reliable"`
		DualTrack          bool   `json:"dualTrack"`
		PublishSilentAudio bool   `json:"publishSilentAudio,omitempty"`
	}{
		JoinLink:           roomURI,
		DisplayName:        "FractureClient",
		VP8FPS:             VideoFPS,
		VP8Batch:           VideoBatch,
		Reliable:           true,
		DualTrack:          false,
		PublishSilentAudio: targetOS == "android" || targetOS == "darwin",
	})
}

// Start opens a pre-bound loopback listener (no close/rebind race), runs TelemostHeadlessJoiner
// with shared network hook enforcement and mTLS pinning, waits until MsgConfigAck within prepCtx,
// and keeps the session running under leaseCtx until Stop() or leaseCtx cancellation.
func Start(
	leaseCtx context.Context,
	prepCtx context.Context,
	req *contract.Request,
	parsed *Parsed,
	env *netenv.Env,
	onReady func(loopbackPort int, endpoints []string),
	onLost func(errorKind string, reason string),
) (*Session, error) {
	if req == nil || parsed == nil {
		return nil, &contract.TypedError{Kind: contract.ErrKindInvalidRequest, Reason: "missing WebRTC signaling parameters"}
	}
	if leaseCtx == nil {
		leaseCtx = context.Background()
	}
	if prepCtx == nil {
		prepCtx = leaseCtx
	}
	if err := leaseCtx.Err(); err != nil {
		return nil, classifyJoinerError(err)
	}
	if err := prepCtx.Err(); err != nil {
		return nil, classifyJoinerError(err)
	}

	roomSecret := parsed.Params.RoomURI

	clientTLS, err := ClientTLSConfig(parsed.ClientKey, parsed.Params.CreatorSPKISHA256)
	if err != nil {
		return nil, &contract.TypedError{Kind: contract.ErrKindInvalidRequest, Reason: err.Error(), Err: err}
	}
	var recoveryClient *recovery.Client
	if signer, ok := parsed.ClientKey.PrivateKey.(crypto.Signer); ok {
		pin, _ := hex.DecodeString(strings.TrimSpace(parsed.Params.CreatorSPKISHA256))
		recoveryClient, _ = recovery.NewClient(signer, [sha256.Size]byte(pin))
	}

	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return nil, &contract.TypedError{Kind: contract.ErrKindTransportFailed, Reason: "loopback bind failed", Err: err}
	}
	tcpAddr, ok := ln.Addr().(*net.TCPAddr)
	if !ok || tcpAddr.Port <= 0 {
		_ = ln.Close()
		return nil, &contract.TypedError{Kind: contract.ErrKindTransportFailed, Reason: "invalid bound loopback address"}
	}
	port := tcpAddr.Port

	sessCtx, sessCancel := context.WithCancel(leaseCtx)
	status := &joinerStatus{errCh: make(chan error, 1)}

	resolveFn := func(hostname string) (string, error) {
		ips, err := env.ResolveHost(sessCtx, hostname)
		if err != nil {
			return "", err
		}
		if err := env.ApproveIP(sessCtx, ips[0]); err != nil {
			return "", err
		}
		return ips[0].String(), nil
	}

	// Pre-resolve signaling API endpoint under prepCtx so endpoint_pending / DNS failures surface deterministically.
	apiIPs, err := env.ResolveHost(prepCtx, "cloud-api.yandex.ru")
	if err != nil {
		sessCancel()
		_ = ln.Close()
		return nil, classifyJoinerError(err, roomSecret)
	}
	endpoints := make([]string, 0, len(apiIPs))
	for _, ip := range apiIPs {
		if err := env.ApproveIP(prepCtx, ip); err != nil {
			sessCancel()
			_ = ln.Close()
			return nil, classifyJoinerError(err, roomSecret)
		}
		endpoints = append(endpoints, net.JoinHostPort(ip.String(), "443"))
	}

	j := joiner.NewTelemostHeadlessJoiner(
		func(string, ...any) {}, // Discard verbose upstream logs to prevent room_uri/credential leaks.
		resolveFn,
		status,
		pionConfigurer{ctx: sessCtx, env: env},
		pion.AddTunnelTracks,
		pion.ReadTrack,
	)
	j.DialContext = env.DialContext
	// The preparation owns config retransmission before and after a rotation.
	j.MarkConfigAcked()

	sess := &Session{
		joiner:  j,
		ln:      ln,
		port:    port,
		runDone: make(chan struct{}),
		cancel:  sessCancel,
	}

	configAckCh := make(chan struct{})

	var bridgeOnce sync.Once
	j.OnConnected = func(tun tunnel.DataTunnel) {
		bridgeOnce.Do(func() {
			prep := recovery.NewPreparation(tun, recoveryClient)
			bridge := newJoinerStreamBridge(ln, tun, clientTLS, prep.Ack, func(reason string) {
				go func() { _ = sess.Stop() }()
				if onLost != nil {
					onLost(contract.ErrKindTransportFailed, reason)
				}
			}, prep.Raw)
			sess.mu.Lock()
			sess.bridge = bridge
			sess.mu.Unlock()
			go func() {
				if !prep.Run(sessCtx, tunnel.EncodeVP8Config(VideoFPS, VideoBatch, 1)) {
					if sessCtx.Err() == nil {
						status.EmitStatusError("WebRTC media session unavailable")
					}
					return
				}
				sess.mu.Lock()
				defer sess.mu.Unlock()
				if sessCtx.Err() == nil {
					bridge.startServing()
					close(configAckCh)
				}
			}()
		})
	}

	paramsJSON, err := encodeClientJoinParameters(roomSecret, runtime.GOOS)
	if err != nil {
		sessCancel()
		close(sess.runDone)
		_ = ln.Close()
		return nil, &contract.TypedError{Kind: contract.ErrKindInvalidRequest, Reason: "failed to encode joiner params", Err: err}
	}

	go func() {
		defer close(sess.runDone)
		j.RunWithContext(sessCtx, string(paramsJSON))
	}()

	select {
	case <-configAckCh:
		if err := prepCtx.Err(); err != nil {
			_ = sess.Stop()
			return nil, classifyJoinerError(err)
		}
		if onReady != nil {
			onReady(port, endpoints)
		}
		return sess, nil
	case joinErr := <-status.errCh:
		_ = sess.Stop()
		return nil, classifyJoinerError(joinErr, roomSecret)
	case <-sess.runDone:
		_ = sess.Stop()
		return nil, &contract.TypedError{Kind: contract.ErrKindTransportFailed, Reason: "WebRTC client exited before config confirmation"}
	case <-prepCtx.Done():
		_ = sess.Stop()
		return nil, classifyJoinerError(prepCtx.Err(), roomSecret)
	case <-leaseCtx.Done():
		_ = sess.Stop()
		return nil, classifyJoinerError(leaseCtx.Err(), roomSecret)
	}
}

// Port returns the bound loopback TCP port.
func (s *Session) Port() int {
	return s.port
}

// Stop deterministically stops the Telemost joiner, stream bridge, and listener, joining goroutines. Idempotent.
func (s *Session) Stop() error {
	var stopErr error
	s.stopOnce.Do(func() {
		if s.cancel != nil {
			s.cancel()
		}
		s.mu.Lock()
		bridge := s.bridge
		s.mu.Unlock()
		if bridge != nil {
			bridge.Close()
		}
		if s.joiner != nil {
			s.joiner.Close()
		}
		if s.ln != nil {
			if err := s.ln.Close(); err != nil && !errors.Is(err, net.ErrClosed) {
				stopErr = err
			}
		}
		if s.runDone != nil {
			<-s.runDone
		}
	})
	return stopErr
}

// Compile-time check for tls.Certificate usage.
var _ = tls.Certificate{}

func sanitizeJoinerErr(err error, secrets ...string) error {
	if err == nil {
		return nil
	}
	var ue *url.Error
	if errors.As(err, &ue) && ue.Err != nil {
		err = fmt.Errorf("%s: %w", ue.Op, ue.Err)
	}
	msg := err.Error()
	for _, s := range secrets {
		if s != "" {
			msg = strings.ReplaceAll(msg, s, "[REDACTED]")
			msg = strings.ReplaceAll(msg, url.QueryEscape(s), "[REDACTED]")
		}
	}
	if msg == err.Error() {
		return err
	}
	return errors.New(msg)
}

func classifyJoinerError(err error, secrets ...string) *contract.TypedError {
	if err == nil {
		return nil
	}
	var te *contract.TypedError
	if errors.As(err, &te) {
		return te
	}
	safeErr := sanitizeJoinerErr(err, secrets...)
	msg := strings.ToLower(safeErr.Error())
	switch {
	case errors.Is(err, context.DeadlineExceeded):
		return &contract.TypedError{Kind: contract.ErrKindDeadlineExceeded, Reason: "prepare deadline exceeded", Err: safeErr}
	case errors.Is(err, context.Canceled):
		return &contract.TypedError{Kind: contract.ErrKindCanceled, Reason: "operation canceled", Err: safeErr}
	case errors.Is(err, netenv.ErrProtectFailed):
		return &contract.TypedError{Kind: contract.ErrKindTransportFailed, Reason: "socket protection failed", Err: safeErr}
	case strings.Contains(msg, "approve") || strings.Contains(msg, "endpoint"):
		return &contract.TypedError{Kind: contract.ErrKindEndpointBlocked, Reason: "endpoint blocked by route gate", Err: safeErr}
	case strings.Contains(msg, "resolve") || strings.Contains(msg, "dns"):
		return &contract.TypedError{Kind: contract.ErrKindDNSFailed, Reason: "dns resolution failed", Err: safeErr}
	case strings.Contains(msg, "status 401") || strings.Contains(msg, "status 403") || strings.Contains(msg, "status 404"):
		return &contract.TypedError{Kind: contract.ErrKindBootstrapUnavailable, Reason: "WebRTC session unavailable or unauthorized", Err: safeErr}
	default:
		return &contract.TypedError{Kind: contract.ErrKindTransportFailed, Reason: "WebRTC signaling transport failed", Err: safeErr}
	}
}
