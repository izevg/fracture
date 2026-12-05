package mobile

import (
	"context"
	"crypto/mlkem"
	"encoding/base64"
	"encoding/json"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"
	"fracture.local/relay/ports"
	"fracture.local/relay/registry"
	"fracture.local/relay/session"
)

type testHooks struct{}

func (testHooks) ProtectAndBind(_ int64, _ int64) bool { return true }
func (testHooks) Resolve(_ string, _ int64) (string, error) {
	return `["127.0.0.1"]`, nil
}

type testEvents struct {
	ch chan contract.Event
}

func (e *testEvents) OnEvent(msg string) {
	var ev contract.Event
	if json.Unmarshal([]byte(msg), &ev) == nil {
		e.ch <- ev
	}
}

type noopProv struct{}

func (noopProv) Stop() error { return nil }

func mobileVKRequest(t *testing.T) string {
	t.Helper()
	dk, err := mlkem.GenerateKey768()
	if err != nil {
		t.Fatal(err)
	}
	pub := base64.StdEncoding.EncodeToString(dk.EncapsulationKey().Bytes())
	rawReq, err := json.Marshal(map[string]any{
		"version":       1,
		"generation":    5,
		"network_epoch": 2,
		"binding_id":    "android-vk",
		"provider":      "vk_turn",
		"wire_version":  1,
		"deadline_ms":   5000,
		"parameters": map[string]any{
			"turnable_client": map[string]any{
				"type":        "relay",
				"platform_id": "vk.com",
				"user_uuid":   "11111111-1111-4111-8111-111111111111",
				"call_id":     "fixture-vk-room",
				"gateway":     "vk-fixture.example:26000",
				"proto":       "dtls",
				"peers":       1,
				"encryption":  "handshake",
				"pub_key":     pub,
				"routes":      []map[string]any{{"route_id": "r1", "socket": "tcp", "transport": "mpath"}},
			},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	return string(rawReq)
}

func TestMobilePrepareAndStop(t *testing.T) {
	if _, err := Prepare("{}", nil, &testEvents{ch: make(chan contract.Event, 1)}); err == nil {
		t.Fatal("expected error when hooks is nil")
	}
	if _, err := Prepare("{}", testHooks{}, nil); err == nil {
		t.Fatal("expected error when events is nil")
	}

	m := session.NewManagerWithStarter(registry.Default(), func(
		_ context.Context,
		_ context.Context,
		_ *registry.ValidatedCall,
		_ *netenv.Env,
		cb ports.Callbacks,
	) (ports.Session, error) {
		cb.OnReady(51234, []string{"127.0.0.1:26000"})
		return noopProv{}, nil
	})

	ev := &testEvents{ch: make(chan contract.Event, 8)}
	lease, err := prepareWithManager(m, mobileVKRequest(t), testHooks{}, ev)
	if err != nil || lease <= 0 {
		t.Fatalf("prepareWithManager failed: lease=%d err=%v", lease, err)
	}

	var gotReady bool
	timeout := time.After(2 * time.Second)
	for !gotReady {
		select {
		case e := <-ev.ch:
			if e.Kind == contract.EventReady {
				gotReady = true
				if e.LoopbackPort != 51234 || e.Lease != lease {
					t.Fatalf("unexpected ready event: %+v", e)
				}
			}
		case <-timeout:
			t.Fatal("timed out waiting for ready event")
		}
	}

	if err := m.Stop(lease); err != nil {
		t.Fatalf("stop failed: %v", err)
	}
}

type networkHookSpy struct {
	calls atomic.Int32
}

func (h *networkHookSpy) ProtectAndBind(int64, int64) bool {
	h.calls.Add(1)
	return false
}

func (h *networkHookSpy) Resolve(string, int64) (string, error) {
	h.calls.Add(1)
	return `["127.0.0.1"]`, nil
}

func TestMobileVKWithoutBootstrapFailsClosed(t *testing.T) {
	hooks := &networkHookSpy{}
	events := &testEvents{ch: make(chan contract.Event, 4)}
	lease, err := Prepare(mobileVKRequest(t), hooks, events)
	if err != nil || lease <= 0 {
		t.Fatalf("prepare failed: lease=%d err=%v", lease, err)
	}
	t.Cleanup(func() { _ = Stop(lease) })
	deadline := time.After(2 * time.Second)
	for _, kind := range []string{contract.EventPreparing, contract.EventFailed} {
		select {
		case ev := <-events.ch:
			if ev.Kind != kind || ev.Lease != lease || ev.Generation != 5 || ev.NetworkEpoch != 2 {
				t.Fatalf("unexpected %s event: %+v", kind, ev)
			}
			if kind == contract.EventFailed && (ev.ErrorKind != contract.ErrKindBootstrapUnavailable ||
				ev.LoopbackPort != 0 || len(ev.PhysicalEndpoints) != 0 ||
				strings.Contains(ev.Reason, "fixture-vk-room")) {
				t.Fatalf("unexpected bootstrap failure: %+v", ev)
			}
		case <-deadline:
			t.Fatalf("timed out waiting for %s", kind)
		}
	}
	if err := Stop(lease); err != nil {
		t.Fatalf("stop failed: %v", err)
	}
	if calls := hooks.calls.Load(); calls != 0 {
		t.Fatalf("network hooks invoked %d times without VK bootstrap", calls)
	}
}
