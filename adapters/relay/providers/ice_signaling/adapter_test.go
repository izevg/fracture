package icesignaling

import (
	"bytes"
	"context"
	"crypto/mlkem"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"

	"github.com/pion/turn/v5"
	tcommon "github.com/theairblow/turnable/pkg/common"
	tconfig "github.com/theairblow/turnable/pkg/config"
	"github.com/theairblow/turnable/pkg/config/providers"
	"github.com/theairblow/turnable/pkg/connection"
	"github.com/theairblow/turnable/pkg/connection/relay"
	"github.com/theairblow/turnable/pkg/engine"
	tvk "github.com/theairblow/turnable/pkg/platform/vk"
)

type spyHooks struct {
	protectCount atomic.Int32
	lastEpoch    atomic.Int64
}

type turnPoolHooks struct{ spyHooks }

func (*turnPoolHooks) Resolve(host string, _ int64) (string, error) {
	switch host {
	case "primary.example.invalid":
		return `["192.0.2.1"]`, nil
	case "backup.example.invalid":
		return `["192.0.2.2", "2001:db8::2"]`, nil
	default:
		return "", fmt.Errorf("unexpected DNS lookup for %q", host)
	}
}

func TestCollectPhysicalEndpointsIncludesAllTURNAddresses(t *testing.T) {
	raw, _ := json.Marshal(map[string]any{
		"address":         "primary.example.invalid:3478",
		"extra_addresses": []string{"backup.example.invalid:3479", "192.0.2.1:3478"},
	})
	var credentials TurnCredentials
	if err := json.Unmarshal(raw, &credentials); err != nil {
		t.Fatal(err)
	}
	env := &netenv.Env{Hooks: &turnPoolHooks{}, RequireHooks: true}
	params := &Parameters{
		TurnableClient:  TurnableRelayClientV087{Gateway: "unexpected.example.invalid:26000"},
		TurnCredentials: &credentials,
	}

	got, err := collectPhysicalEndpoints(context.Background(), env, params)

	if err != nil {
		t.Fatal(err)
	}
	if want := []string{"192.0.2.1:3478", "192.0.2.2:3479", "[2001:db8::2]:3479"}; !slices.Equal(got, want) {
		t.Fatalf("physical endpoints = %v, want %v", got, want)
	}
}

func TestTurnableDiagnosticsExposeOnlySafeMpathFields(t *testing.T) {
	var output bytes.Buffer
	log := newMpathLogger(&output)

	log.Info("unrecognized message with test-password")
	log.With("username", "test-user").Debug("mpath stats", "paths", 2, "error", errors.New("test-password"))

	got := output.String()
	if !strings.Contains(got, "level=INFO") || !strings.Contains(got, `msg="mpath stats"`) || !strings.Contains(got, "paths=2") {
		t.Fatalf("missing mpath diagnostics: %q", got)
	}
	if strings.Contains(got, "test-user") || strings.Contains(got, "test-password") {
		t.Fatalf("credentials reached diagnostics: %q", got)
	}
}

func (s *spyHooks) ProtectAndBind(_ int64, epoch int64) bool {
	s.protectCount.Add(1)
	s.lastEpoch.Store(epoch)
	return true
}

func (s *spyHooks) Resolve(host string, _ int64) (string, error) {
	if ip := net.ParseIP(host); ip != nil {
		return fmt.Sprintf("[%q]", ip.String()), nil
	}
	return `["127.0.0.1"]`, nil
}

func startLocalTURNServer(t *testing.T, user, pass string) (string, func()) {
	t.Helper()
	pc, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("turn udp listen: %v", err)
	}
	srv, err := turn.NewServer(turn.ServerConfig{
		Realm: "fracture.test",
		AuthHandler: func(ra *turn.RequestAttributes) (string, []byte, bool) {
			if ra != nil && ra.Username == user {
				return user, turn.GenerateAuthKey(user, "fracture.test", pass), true
			}
			return "", nil, false
		},
		PacketConnConfigs: []turn.PacketConnConfig{
			{
				PacketConn: pc,
				RelayAddressGenerator: &turn.RelayAddressGeneratorStatic{
					RelayAddress: net.ParseIP("127.0.0.1"),
					Address:      "127.0.0.1",
				},
			},
		},
	})
	if err != nil {
		_ = pc.Close()
		t.Fatalf("turn.NewServer: %v", err)
	}
	return pc.LocalAddr().String(), func() {
		_ = srv.Close()
		_ = pc.Close()
	}
}

func TestControlledVKRouteEndToEnd(t *testing.T) {
	// 1. Start local TCP echo backend simulating VPS Xray REALITY inbound.
	backendLn, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("backend listen: %v", err)
	}
	defer backendLn.Close()
	backendPort := backendLn.Addr().(*net.TCPAddr).Port

	go func() {
		for {
			c, err := backendLn.Accept()
			if err != nil {
				return
			}
			go func(conn net.Conn) {
				defer conn.Close()
				_, _ = io.Copy(conn, conn)
			}(c)
		}
	}()

	// 2. Start controlled in-process Pion TURN server.
	const turnUser = "fixture-user"
	const turnPass = "fixture-pass"
	turnAddr, stopTURN := startLocalTURNServer(t, turnUser, turnPass)
	defer stopTURN()

	// 3. Pick a free UDP port for the Turnable relay server.
	probeUDP, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	srvAddr := probeUDP.LocalAddr().String()
	_ = probeUDP.Close()

	// 4. Generate ML-KEM-768 keypair and start Turnable relay server with JSONProvider.
	dk, err := mlkem.GenerateKey768()
	if err != nil {
		t.Fatal(err)
	}
	pubB64 := base64.StdEncoding.EncodeToString(dk.EncapsulationKey().Bytes())
	privB64 := base64.StdEncoding.EncodeToString(dk.Bytes())

	const userUUID = "22222222-2222-4222-8222-222222222222"
	const routeID = "xray-reality"

	provFile := filepath.Join(t.TempDir(), "provider.json")
	provJSON, _ := json.Marshal(map[string]any{
		"routes": []map[string]any{{
			"id":         routeID,
			"address":    "127.0.0.1",
			"port":       backendPort,
			"socket":     "tcp",
			"transport":  "mpath",
			"encryption": "handshake",
			"name":       "test",
		}},
		"users": []map[string]any{{
			"uuid":           userUUID,
			"allowed_routes": []string{routeID},
			"type":           "relay",
			"peers":          1,
		}},
	})
	if err := os.WriteFile(provFile, provJSON, 0o600); err != nil {
		t.Fatal(err)
	}
	prov, err := providers.GetProvider("json")
	if err != nil {
		t.Fatal(err)
	}
	cfgJSON, _ := json.Marshal(map[string]any{"path": provFile})
	if err := prov.Update(cfgJSON); err != nil {
		t.Fatal(err)
	}

	srvCfg := &relay.ServerConfig{
		ServerConfig: tconfig.ServerConfig{
			Type:       "relay",
			PlatformID: "vk.com",
			CallID:     "fixture-call",
		},
		Proto:      "dtls",
		PubKey:     pubB64,
		PrivKey:    privB64,
		PublicIP:   "127.0.0.1",
		ListenAddr: srvAddr,
	}
	srv := engine.NewTurnableServer(srvCfg, prov)
	srv.SetLogger(slog.New(slog.NewTextHandler(io.Discard, nil)))
	if err := srv.Start(); err != nil {
		t.Fatalf("TurnableServer.Start: %v", err)
	}
	defer func() { _ = srv.Stop() }()

	// 5. Validate and start our VK client adapter with controlled TURN fixture + ProtectAndBind hooks.
	reqRaw, _ := json.Marshal(map[string]any{
		"version":       1,
		"generation":    1,
		"network_epoch": 7,
		"binding_id":    "vk-controlled-test",
		"provider":      "vk_turn",
		"wire_version":  WireVersionCredentials,
		"deadline_ms":   15000,
		"parameters": map[string]any{
			"turn_credentials": map[string]any{
				"address": turnAddr, "username": turnUser, "password": turnPass,
				"expires_at": time.Now().Add(time.Minute).Unix(),
			},
			"turnable_client": map[string]any{
				"type":        "relay",
				"platform_id": "vk.com",
				"user_uuid":   userUUID,
				"call_id":     "fixture-call",
				"gateway":     srvAddr,
				"proto":       "dtls",
				"peers":       1,
				"encryption":  "handshake",
				"pub_key":     pubB64,
				"routes":      []map[string]any{{"route_id": routeID, "socket": "tcp", "transport": "mpath"}},
			},
		},
	})

	req, terr := contract.ParseAndValidateEnvelope(string(reqRaw))
	if terr != nil {
		t.Fatalf("ParseAndValidateEnvelope: %v", terr)
	}
	params, terr := ParseParams(req.WireVersion, req.Parameters)
	if terr != nil {
		t.Fatalf("ParseParams: %v", terr)
	}

	hooks := &spyHooks{}
	env := &netenv.Env{Hooks: hooks, NetworkEpoch: 7, RequireHooks: true}

	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()

	var readyPort int
	var readyEndpoints []string
	sess, err := Start(
		ctx,
		ctx,
		req,
		params,
		env,
		func(port int, endpoints []string) {
			readyPort = port
			readyEndpoints = endpoints
		},
		func(kind, reason string) {
			t.Errorf("unexpected onLost: %s %s", kind, reason)
		},
	)
	if err != nil {
		t.Fatalf("vk.Start: %v", err)
	}

	if readyPort <= 0 || readyPort != sess.Port() {
		t.Fatalf("expected valid bound loopback port, got readyPort=%d sess.Port=%d", readyPort, sess.Port())
	}
	if len(readyEndpoints) != 1 || readyEndpoints[0] != turnAddr {
		t.Fatalf("expected only the physical TURN endpoint, got %v", readyEndpoints)
	}
	if hooks.protectCount.Load() == 0 || hooks.lastEpoch.Load() != 7 {
		t.Fatalf("expected ProtectAndBind invoked with epoch 7, count=%d epoch=%d", hooks.protectCount.Load(), hooks.lastEpoch.Load())
	}

	// 6. Send traffic through bound loopback port -> TURN -> DTLS -> mpath -> TurnableServer -> echo backend!
	conn, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", readyPort), 5*time.Second)
	if err != nil {
		t.Fatalf("dial bound loopback port %d: %v", readyPort, err)
	}
	want := []byte("fracture-vk-turn-controlled-e2e-ok")
	if _, err := conn.Write(want); err != nil {
		t.Fatal(err)
	}
	got := make([]byte, len(want))
	_ = conn.SetReadDeadline(time.Now().Add(5 * time.Second))
	if _, err := io.ReadFull(conn, got); err != nil {
		t.Fatalf("read echoed bytes: %v", err)
	}
	_ = conn.Close()
	if !bytes.Equal(got, want) {
		t.Fatalf("echo mismatch: got %q, want %q", got, want)
	}

	// 7. Deterministic idempotent Stop closes the loopback listener cleanly.
	if err := sess.Stop(); err != nil {
		t.Fatalf("sess.Stop: %v", err)
	}
	_ = sess.Stop()
	if _, err := net.DialTimeout("tcp", fmt.Sprintf("127.0.0.1:%d", readyPort), 250*time.Millisecond); err == nil {
		t.Fatalf("expected listener port %d closed after Stop", readyPort)
	}
}

type noVKNetworkHooks struct {
	anyResolveAttempted atomic.Bool
	anyProtectAttempted atomic.Bool
	rejectResolve       bool
}

func (n *noVKNetworkHooks) ProtectAndBind(_ int64, _ int64) bool {
	n.anyProtectAttempted.Store(true)
	return true
}
func (n *noVKNetworkHooks) Resolve(host string, _ int64) (string, error) {
	n.anyResolveAttempted.Store(true)
	if n.rejectResolve {
		return "", errors.New("resolve blocked in test")
	}
	if ip := net.ParseIP(host); ip != nil {
		return fmt.Sprintf("[%q]", ip.String()), nil
	}
	return `["127.0.0.1"]`, nil
}

func validVKTestRequest(t *testing.T, srvAddr string) (*contract.Request, *Parameters) {
	t.Helper()
	dk, err := mlkem.GenerateKey768()
	if err != nil {
		t.Fatal(err)
	}
	pubB64 := base64.StdEncoding.EncodeToString(dk.EncapsulationKey().Bytes())
	reqRaw, _ := json.Marshal(map[string]any{
		"version":       1,
		"generation":    1,
		"network_epoch": 1,
		"binding_id":    "vk-neg-test",
		"provider":      "vk_turn",
		"wire_version":  1,
		"deadline_ms":   5000,
		"parameters": map[string]any{
			"turnable_client": map[string]any{
				"type":        "relay",
				"platform_id": "vk.com",
				"user_uuid":   "22222222-2222-4222-8222-222222222222",
				"call_id":     "fixture-call",
				"gateway":     srvAddr,
				"proto":       "dtls",
				"peers":       1,
				"encryption":  "handshake",
				"pub_key":     pubB64,
				"routes":      []map[string]any{{"route_id": "xray-reality", "socket": "tcp", "transport": "mpath"}},
			},
		},
	})
	req, terr := contract.ParseAndValidateEnvelope(string(reqRaw))
	if terr != nil {
		t.Fatalf("ParseAndValidateEnvelope: %v", terr)
	}
	params, terr := ParseParams(req.WireVersion, req.Parameters)
	if terr != nil {
		t.Fatalf("ParseParams: %v", terr)
	}
	return req, params
}

func TestVKMissingBootstrapFailsClosedWithoutNetwork(t *testing.T) {
	req, params := validVKTestRequest(t, "127.0.0.1:26000")
	hooks := &noVKNetworkHooks{}
	env := &netenv.Env{Hooks: hooks, NetworkEpoch: 1, RequireHooks: true}

	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()

	_, err := Start(ctx, ctx, req, params, env, nil, nil)
	if err == nil {
		t.Fatalf("expected Start without bootstrap to fail closed")
	}
	var te *contract.TypedError
	if !errors.As(err, &te) || te.Kind != contract.ErrKindBootstrapUnavailable {
		t.Fatalf("expected ErrKindBootstrapUnavailable, got %T (%v)", err, err)
	}
	if hooks.anyResolveAttempted.Load() || hooks.anyProtectAttempted.Load() {
		t.Fatalf("expected zero resolve/socket hooks before bootstrap check: resolve=%v protect=%v", hooks.anyResolveAttempted.Load(), hooks.anyProtectAttempted.Load())
	}
}

func TestVKChallengeErrorPropagatesBootstrapUnavailable(t *testing.T) {
	for _, err := range []error{tvk.ErrChallengeRequired, tvk.ErrBootstrapMissing} {
		te := classifyError(fmt.Errorf("wrapped: %w", err))
		if te.Kind != contract.ErrKindBootstrapUnavailable {
			t.Fatalf("expected bootstrap_unavailable for %v, got %s", err, te.Kind)
		}
	}

	evCh := make(chan connection.ConnectEvent, 1)
	lostCh := make(chan string, 1)
	s := &Session{watchDone: make(chan struct{})}
	evCh <- connection.ConnectEvent{Err: fmt.Errorf("%w: %w", connection.ErrFatal, tvk.ErrChallengeRequired)}
	close(evCh)
	go s.watchEvents(evCh, func(kind, _ string) {
		lostCh <- kind
	})
	select {
	case kind := <-lostCh:
		if kind != contract.ErrKindBootstrapUnavailable {
			t.Fatalf("expected onLost kind bootstrap_unavailable, got %s", kind)
		}
	case <-time.After(2 * time.Second):
		t.Fatalf("timed out waiting for onLost propagation")
	}
}

func TestVKStartupCancellationStopsCleanly(t *testing.T) {
	// Point to an unreachable local TURN port with fixture so VK auth doesn't fast-fail,
	// forcing handshake wait until prepCtx cancels.
	turnPC, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	turnAddr := turnPC.LocalAddr().String()
	_ = turnPC.Close()

	req, params := validVKTestRequest(t, "127.0.0.1:26001")
	env := &netenv.Env{Hooks: &spyHooks{}, NetworkEpoch: 1, RequireHooks: true}

	leaseCtx, leaseCancel := context.WithCancel(context.Background())
	defer leaseCancel()
	prepCtx, prepCancel := context.WithTimeout(leaseCtx, 150*time.Millisecond)
	defer prepCancel()

	req.WireVersion = WireVersionCredentials
	params.TurnCredentials = &TurnCredentials{
		Address: turnAddr, Username: "u", Password: "p", ExpiresAt: time.Now().Add(time.Minute).Unix(),
	}
	_, err = Start(leaseCtx, prepCtx, req, params, env, nil, nil)
	if err == nil {
		t.Fatalf("expected deadline/cancel error during startup")
	}
	var te *contract.TypedError
	if !errors.As(err, &te) || (te.Kind != contract.ErrKindDeadlineExceeded && te.Kind != contract.ErrKindCanceled) {
		t.Fatalf("expected deadline_exceeded/canceled, got %v", err)
	}
}

func TestExpiredVKCredentialsNeverOpenTheNetwork(t *testing.T) {
	request, params := validVKTestRequest(t, "gateway.example.invalid:26000")
	request.WireVersion = WireVersionCredentials
	params.TurnCredentials = &TurnCredentials{
		Address: "turn.example.invalid:3478", Username: "u", Password: "p",
		ExpiresAt: time.Now().Add(-time.Second).Unix(),
	}
	hooks := &noVKNetworkHooks{}
	env := &netenv.Env{Hooks: hooks, RequireHooks: true}

	_, err := Start(context.Background(), context.Background(), request, params, env, nil, nil)

	var typed *contract.TypedError
	if !errors.As(err, &typed) || typed.Kind != contract.ErrKindBootstrapUnavailable {
		t.Fatalf("expired credentials returned %v", err)
	}
	if hooks.anyResolveAttempted.Load() || hooks.anyProtectAttempted.Load() {
		t.Fatal("expired authorization reached the network")
	}
}

func TestVKCredentialExpiryClosesAnActiveListener(t *testing.T) {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = ln.Close() })
	sess := &Session{ln: ln, cancelWatchStop: make(chan struct{})}
	var failure string

	sess.watchLease(context.Background(), time.Now().Add(-time.Second), func(kind, _ string) {
		failure = kind
	})

	if failure != contract.ErrKindBootstrapUnavailable {
		t.Fatalf("expired active lease reported %q", failure)
	}
	if conn, err := net.DialTimeout("tcp", ln.Addr().String(), 100*time.Millisecond); err == nil {
		_ = conn.Close()
		t.Fatal("expired authorization left the listener open")
	}
}

func TestVKStartWithBootstrapCancelRace(t *testing.T) {
	req, params := validVKTestRequest(t, "127.0.0.1:26002")
	tokens := &tcommon.VKBootstrapTokens{
		AnonymToken: "synthetic-anonym-token",
		SessionKey:  "synthetic-session-key",
	}

	// Hooks reject Resolve immediately for non-loopback hosts so StartWithBootstrap enters Turnable
	// StartWithListeners with credentials and exercises WaitGroup stop lifecycle cleanly with zero network.
	hooks := &noVKNetworkHooks{rejectResolve: true}
	env := &netenv.Env{Hooks: hooks, NetworkEpoch: 1, RequireHooks: true}

	leaseCtx, leaseCancel := context.WithCancel(context.Background())
	defer leaseCancel()
	prepCtx, prepCancel := context.WithTimeout(leaseCtx, 80*time.Millisecond)
	defer prepCancel()

	_, err := StartWithBootstrap(leaseCtx, prepCtx, req, params, env, tokens, nil, nil)
	if err == nil {
		t.Fatal("expected error from canceled/blocked StartWithBootstrap")
	}
}
