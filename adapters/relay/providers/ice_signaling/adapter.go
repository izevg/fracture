package icesignaling

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net"
	"os"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"
	"fracture.local/relay/ports"

	tcommon "github.com/theairblow/turnable/pkg/common"
	tconfig "github.com/theairblow/turnable/pkg/config"
	"github.com/theairblow/turnable/pkg/connection"
	"github.com/theairblow/turnable/pkg/connection/relay"
	"github.com/theairblow/turnable/pkg/engine"
	_ "github.com/theairblow/turnable/pkg/init" // registers Turnable handlers
	tvk "github.com/theairblow/turnable/pkg/platform/vk"
)

// Provider implements ports.Provider for the VK TURN relay adapter.
type Provider struct {
	lifecycle ports.Lifecycle
}

// NewProvider returns an active VK TURN provider adapter.
func NewProvider() *Provider {
	return NewProviderWithLifecycle(ports.LifecycleActive)
}

// NewProviderWithLifecycle constructs a VK TURN provider with an explicit lifecycle state
// so deprecated or retired bypasses can be disabled cleanly without removing code.
func NewProviderWithLifecycle(lifecycle ports.Lifecycle) *Provider {
	return &Provider{lifecycle: lifecycle}
}

func (p *Provider) ID() string                 { return ProviderID }
func (p *Provider) Lifecycle() ports.Lifecycle { return p.lifecycle }
func (p *Provider) Wires() []int               { return []int{WireVersionV1, WireVersionCredentials} }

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
	vkParams, ok := params.(*Parameters)
	if !ok || vkParams == nil {
		return nil, &contract.TypedError{Kind: contract.ErrKindInvalidRequest, Reason: "missing ICE signaling parameters"}
	}
	return startInternal(leaseCtx, prepCtx, req, vkParams, env, cb.OnReady, cb.OnLost, nil)
}

// Session owns one active VK Turnable client instance and its pre-bound loopback listener.
type Session struct {
	client *engine.TurnableClient
	ln     net.Listener
	port   int

	stopping        atomic.Bool
	stopOnce        sync.Once
	cancelWatchStop chan struct{}
	watchStarted    atomic.Bool
	watchDone       chan struct{}
}

// Start opens a loopback listener (with no close/rebind race), configures Turnable with NetHooks,
// enforces RequireExplicitBootstrap (never anonymous fallback), waits for handshake within prepCtx,
// and runs the active session under leaseCtx until Stop() or leaseCtx cancellation.
func Start(
	leaseCtx context.Context,
	prepCtx context.Context,
	req *contract.Request,
	params *Parameters,
	env *netenv.Env,
	onReady func(loopbackPort int, endpoints []string),
	onLost func(errorKind string, reason string),
) (*Session, error) {
	return startInternal(leaseCtx, prepCtx, req, params, env, onReady, onLost, nil)
}

// StartWithBootstrap is an explicit runtime entry point for trusted approved VK bootstrap tokens
// supplied outside manifest JSON.
func StartWithBootstrap(
	leaseCtx context.Context,
	prepCtx context.Context,
	req *contract.Request,
	params *Parameters,
	env *netenv.Env,
	bootstrap *tcommon.VKBootstrapTokens,
	onReady func(loopbackPort int, endpoints []string),
	onLost func(errorKind string, reason string),
) (*Session, error) {
	return startInternal(leaseCtx, prepCtx, req, params, env, onReady, onLost, bootstrap)
}

func startInternal(
	leaseCtx context.Context,
	prepCtx context.Context,
	req *contract.Request,
	params *Parameters,
	env *netenv.Env,
	onReady func(loopbackPort int, endpoints []string),
	onLost func(errorKind string, reason string),
	bootstrap *tcommon.VKBootstrapTokens,
) (*Session, error) {
	if req == nil || params == nil {
		return nil, &contract.TypedError{Kind: contract.ErrKindInvalidRequest, Reason: "missing ICE signaling parameters"}
	}
	if leaseCtx == nil {
		leaseCtx = context.Background()
	}
	if prepCtx == nil {
		prepCtx = leaseCtx
	}
	if err := leaseCtx.Err(); err != nil {
		return nil, classifyError(err)
	}
	if err := prepCtx.Err(); err != nil {
		return nil, classifyError(err)
	}
	turn := params.TurnCredentials
	if (req.WireVersion == WireVersionCredentials) != (turn != nil) {
		return nil, &contract.TypedError{Kind: contract.ErrKindInvalidRequest, Reason: "ICE signaling wire version and relay credentials do not match"}
	}
	if turn == nil && (bootstrap == nil || strings.TrimSpace(bootstrap.AnonymToken) == "" || strings.TrimSpace(bootstrap.SessionKey) == "") {
		return nil, &contract.TypedError{
			Kind:   contract.ErrKindBootstrapUnavailable,
			Reason: "explicit approved ICE signaling bootstrap credentials required",
		}
	}
	var expiry time.Time
	if turn != nil {
		expiry = time.Unix(turn.ExpiresAt, 0)
		if !time.Now().Before(expiry) {
			return nil, expiredTURNCredentials()
		}
		var cancel context.CancelFunc
		prepCtx, cancel = context.WithDeadline(prepCtx, expiry)
		defer cancel()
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

	cfg := buildTurnableConfig(params.TurnableClient)
	hooks := buildTurnableNetHooks(env, bootstrap, turn)

	endpoints, err := collectPhysicalEndpoints(prepCtx, env, params)
	if err != nil {
		_ = ln.Close()
		return nil, classifyError(err)
	}

	client := engine.NewTurnableClient(cfg)
	logger := slog.New(slog.NewTextHandler(io.Discard, nil))
	if os.Getenv("FRACTURE_RELAY_DEBUG") == "1" {
		logger = newMpathLogger(os.Stderr)
	}
	client.SetLogger(logger)
	client.SetNetHooks(hooks)

	if err := client.StartWithListeners([]net.Listener{ln}, []string{ln.Addr().String()}); err != nil {
		_ = ln.Close()
		return nil, classifyError(err)
	}

	events := client.Events()
	sess := &Session{
		client:          client,
		ln:              ln,
		port:            port,
		cancelWatchStop: make(chan struct{}),
		watchDone:       make(chan struct{}),
	}

	// Wait for the initial session outcome (or cancellation/deadline).
	for {
		select {
		case <-leaseCtx.Done():
			_ = sess.Stop()
			return nil, classifyError(leaseCtx.Err())
		case <-prepCtx.Done():
			_ = sess.Stop()
			if !expiry.IsZero() && !time.Now().Before(expiry) {
				return nil, expiredTURNCredentials()
			}
			return nil, classifyError(prepCtx.Err())
		case ev, ok := <-events:
			if !ok {
				_ = sess.Stop()
				return nil, &contract.TypedError{Kind: contract.ErrKindTransportFailed, Reason: "turnable session closed before ready"}
			}
			if ev.Connected {
				if !expiry.IsZero() && !time.Now().Before(expiry) {
					_ = sess.Stop()
					return nil, expiredTURNCredentials()
				}
				sess.watchStarted.Store(true)
				if onReady != nil {
					onReady(port, endpoints)
				}
				go sess.watchEvents(events, onLost)
				go sess.watchLease(leaseCtx, expiry, onLost)
				return sess, nil
			}
			if ev.Err != nil {
				if errors.Is(ev.Err, connection.ErrFatal) ||
					errors.Is(ev.Err, tvk.ErrChallengeRequired) ||
					errors.Is(ev.Err, tvk.ErrBootstrapMissing) ||
					strings.Contains(ev.Err.Error(), "bootstrap_unavailable") {
					_ = sess.Stop()
					return nil, classifyError(ev.Err)
				}
				// Continue retrying within caller's deadline unless fatal/bootstrap challenge.
			}
		}
	}
}

func expiredTURNCredentials() *contract.TypedError {
	return &contract.TypedError{Kind: contract.ErrKindBootstrapUnavailable, Reason: "ICE signaling credentials expired"}
}

func (s *Session) watchLease(ctx context.Context, expiry time.Time, onLost func(string, string)) {
	var expire <-chan time.Time
	if !expiry.IsZero() {
		timer := time.NewTimer(time.Until(expiry))
		defer timer.Stop()
		expire = timer.C
	}
	select {
	case <-ctx.Done():
		_ = s.Stop()
	case <-expire:
		if !s.stopping.Load() {
			_ = s.Stop()
			if onLost != nil {
				failure := expiredTURNCredentials()
				onLost(failure.Kind, failure.Reason)
			}
		}
	case <-s.cancelWatchStop:
	}
}

func (s *Session) watchEvents(events <-chan connection.ConnectEvent, onLost func(errorKind string, reason string)) {
	defer close(s.watchDone)
	var lastErr error
	for ev := range events {
		if !ev.Connected && ev.Err != nil {
			lastErr = ev.Err
			if errors.Is(ev.Err, connection.ErrFatal) ||
				errors.Is(ev.Err, tvk.ErrChallengeRequired) ||
				errors.Is(ev.Err, tvk.ErrBootstrapMissing) {
				if !s.stopping.Load() && onLost != nil {
					te := classifyError(ev.Err)
					onLost(te.Kind, te.Reason)
				}
				return
			}
		}
	}
	if !s.stopping.Load() && onLost != nil {
		if lastErr != nil {
			te := classifyError(lastErr)
			onLost(te.Kind, te.Reason)
		} else {
			onLost(contract.ErrKindTransportFailed, "vk relay session ended")
		}
	}
}

// Port returns the bound loopback TCP port.
func (s *Session) Port() int {
	return s.port
}

// Stop deterministically stops the Turnable client, closes the listener, and joins goroutines. Idempotent.
func (s *Session) Stop() error {
	var stopErr error
	s.stopOnce.Do(func() {
		s.stopping.Store(true)
		if s.cancelWatchStop != nil {
			close(s.cancelWatchStop)
		}
		if s.client != nil {
			_ = s.client.Stop()
		}
		if s.ln != nil {
			if err := s.ln.Close(); err != nil && !errors.Is(err, net.ErrClosed) {
				stopErr = err
			}
		}
		if s.watchStarted.Load() && s.watchDone != nil {
			<-s.watchDone
		}
	})
	return stopErr
}

func buildTurnableConfig(src TurnableRelayClientV087) *relay.ClientConfig {
	routes := make([]tconfig.ClientRoute, 0, len(src.Routes))
	for _, r := range src.Routes {
		transport := r.Transport
		if transport == "" {
			transport = "mpath"
		}
		routes = append(routes, tconfig.ClientRoute{
			RouteID:   r.RouteID,
			Socket:    r.Socket,
			Transport: transport,
		})
	}
	return &relay.ClientConfig{
		ClientConfig: tconfig.ClientConfig{
			Type:       src.Type,
			PlatformID: src.PlatformID,
			UserUUID:   src.UserUUID,
			CallID:     src.CallID,
			Routes:     routes,
			Name:       src.Name,
		},
		Gateway:    src.Gateway,
		Proto:      src.Proto,
		Cloak:      src.Cloak,
		Peers:      src.Peers,
		Encryption: src.Encryption,
		PubKey:     src.PubKey,
		Mask:       src.Mask,
	}
}

func buildTurnableNetHooks(env *netenv.Env, bootstrap *tcommon.VKBootstrapTokens, turn *TurnCredentials) *tcommon.NetHooks {
	h := &tcommon.NetHooks{
		DisableDiskDNSCache:      true,
		SkipConnectivityWait:     true,
		RequireExplicitBootstrap: true,
		BootstrapTokens:          bootstrap,
	}
	if env != nil {
		h.DialContext = env.DialContext
		h.ListenPacket = env.ListenPacket
		h.LookupIP = env.ResolveHost
	}
	if turn != nil {
		for _, address := range turn.addresses() {
			h.ExplicitTURN = append(h.ExplicitTURN, tcommon.TURNEndpoint{
				Address:  address,
				Username: turn.Username,
				Password: turn.Password,
			})
		}
	}
	return h
}

func collectPhysicalEndpoints(ctx context.Context, env *netenv.Env, p *Parameters) ([]string, error) {
	seen := map[string]struct{}{}
	out := make([]string, 0, 4)
	addEndpoint := func(hostPort string) error {
		host, port, err := net.SplitHostPort(hostPort)
		if err != nil {
			return err
		}
		ips, err := env.ResolveHost(ctx, host)
		if err != nil {
			return fmt.Errorf("dns resolve failed: %w", err)
		}
		for _, ip := range ips {
			ep := net.JoinHostPort(ip.String(), port)
			if _, ok := seen[ep]; ok {
				continue
			}
			if err := env.ApproveIP(ctx, ip); err != nil {
				return fmt.Errorf("endpoint gate rejected: %w", err)
			}
			seen[ep] = struct{}{}
			out = append(out, ep)
		}
		return nil
	}
	addresses := []string{p.TurnableClient.Gateway}
	if p.TurnCredentials != nil {
		addresses = p.TurnCredentials.addresses()
	}
	for _, address := range addresses {
		if err := addEndpoint(address); err != nil {
			return nil, err
		}
	}
	return out, nil
}

func newMpathLogger(out io.Writer) *slog.Logger {
	return slog.New(mpathLogHandler{slog.NewTextHandler(out, &slog.HandlerOptions{Level: slog.LevelInfo})})
}

// Accept upstream debug records, then emit only known mpath messages and counters.
// Other records can contain TURN usernames, request errors or session identifiers.
type mpathLogHandler struct{ output slog.Handler }

func (h mpathLogHandler) Enabled(_ context.Context, level slog.Level) bool {
	return level >= slog.LevelDebug
}

func (h mpathLogHandler) Handle(ctx context.Context, record slog.Record) error {
	switch record.Message {
	case "mpath stats", "mpath shared", "mpath path", "mpath path attached", "mpath path removed",
		"mpath path dead", "mpath path revived", "relay mpath session established", "peer online",
		"peer offline", "number of peers requested forcibly limited to maximum":
	default:
		return nil
	}
	safe := slog.NewRecord(record.Time, slog.LevelInfo, record.Message, record.PC)
	record.Attrs(func(attr slog.Attr) bool {
		switch attr.Key {
		case "path", "i", "paths", "alive", "dead", "peers", "online", "total",
			"requested_peers", "max_peers", "rate_kBps", "rate_kbs", "sent_kbs", "acked_kbs",
			"inflight_kB", "srtt_ms", "min_ms", "ceil_kBps", "sent", "lost", "sent_total",
			"lost_total", "segs", "retrans", "dup", "retransmits", "dg", "dg_drop":
			switch attr.Value.Kind() {
			case slog.KindInt64, slog.KindUint64, slog.KindBool, slog.KindFloat64:
				safe.AddAttrs(attr)
			}
		}
		return true
	})
	return h.output.Handle(ctx, safe)
}

func (h mpathLogHandler) WithAttrs(_ []slog.Attr) slog.Handler { return h }
func (h mpathLogHandler) WithGroup(_ string) slog.Handler      { return h }

func classifyError(err error) *contract.TypedError {
	if err == nil {
		return nil
	}
	var te *contract.TypedError
	if errors.As(err, &te) {
		return te
	}
	switch {
	case errors.Is(err, context.DeadlineExceeded):
		return &contract.TypedError{Kind: contract.ErrKindDeadlineExceeded, Reason: "prepare deadline exceeded", Err: err}
	case errors.Is(err, context.Canceled):
		return &contract.TypedError{Kind: contract.ErrKindCanceled, Reason: "operation canceled", Err: err}
	case errors.Is(err, tvk.ErrChallengeRequired) || errors.Is(err, tvk.ErrBootstrapMissing) || strings.Contains(err.Error(), "bootstrap_unavailable"):
		return &contract.TypedError{Kind: contract.ErrKindBootstrapUnavailable, Reason: "signaling challenge or explicit bootstrap credentials required", Err: err}
	case errors.Is(err, netenv.ErrProtectFailed):
		return &contract.TypedError{Kind: contract.ErrKindTransportFailed, Reason: "socket protection failed", Err: err}
	case strings.Contains(err.Error(), "endpoint gate"):
		return &contract.TypedError{Kind: contract.ErrKindEndpointBlocked, Reason: "endpoint blocked by route gate", Err: err}
	case strings.Contains(err.Error(), "dns resolve"):
		return &contract.TypedError{Kind: contract.ErrKindDNSFailed, Reason: "dns resolution failed", Err: err}
	case strings.Contains(err.Error(), "authorization") || strings.Contains(err.Error(), "handshake"):
		return &contract.TypedError{Kind: contract.ErrKindPeerIncompatible, Reason: "relay peer handshake failed", Err: err}
	default:
		return &contract.TypedError{Kind: contract.ErrKindTransportFailed, Reason: "ICE signaling transport failed", Err: err}
	}
}
