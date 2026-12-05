package registry

import (
	"context"
	"encoding/json"
	"reflect"
	"testing"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"
	"fracture.local/relay/ports"
)

type stubProvider struct {
	id        string
	lifecycle ports.Lifecycle
	wires     []int
}

func (s *stubProvider) ID() string                 { return s.id }
func (s *stubProvider) Lifecycle() ports.Lifecycle { return s.lifecycle }
func (s *stubProvider) Wires() []int               { return s.wires }
func (s *stubProvider) ParseParams(_ int, raw json.RawMessage) (any, *contract.TypedError) {
	var m map[string]any
	if err := json.Unmarshal(raw, &m); err != nil {
		return nil, ports.InvalidRequest("bad stub params")
	}
	return m, nil
}
func (s *stubProvider) Start(
	_ context.Context,
	_ context.Context,
	_ *contract.Request,
	_ any,
	_ *netenv.Env,
	_ ports.Callbacks,
) (ports.Session, error) {
	return nil, nil
}

func TestRegistryLifecycleAndCustomProviderExtension(t *testing.T) {
	active := &stubProvider{id: "custom_quic", lifecycle: ports.LifecycleActive, wires: []int{1, 3}}
	deprecated := &stubProvider{id: "legacy_sfu", lifecycle: ports.LifecycleDeprecated, wires: []int{1}}
	disabled := &stubProvider{id: "retired_turn", lifecycle: ports.LifecycleDisabled, wires: []int{2}}

	reg := New(active, deprecated, disabled)

	if got := reg.ActiveProviderIDs(); !reflect.DeepEqual(got, []string{"custom_quic", "legacy_sfu"}) {
		t.Fatalf("unexpected active providers: %v", got)
	}
	if got := reg.SupportedWires(); !reflect.DeepEqual(got, []int{1, 3}) {
		t.Fatalf("unexpected supported wires: %v", got)
	}

	// Retired provider refuses new leases with ErrKindProviderDisabled.
	retiredReq := `{"version":1,"generation":1,"network_epoch":0,"binding_id":"b1","provider":"retired_turn","wire_version":2,"deadline_ms":1000,"parameters":{}}`
	if _, terr := reg.ParseAndValidate(retiredReq); terr == nil || terr.Kind != contract.ErrKindProviderDisabled {
		t.Fatalf("expected provider_disabled for retired provider, got %+v", terr)
	}

	// Custom third provider works with zero changes to contract/ or session/.
	customReq := `{"version":1,"generation":1,"network_epoch":0,"binding_id":"b2","provider":"custom_quic","wire_version":3,"deadline_ms":1000,"parameters":{"endpoint":"1.2.3.4:443"}}`
	call, terr := reg.ParseAndValidate(customReq)
	if terr != nil {
		t.Fatalf("expected custom provider to validate, got %v", terr)
	}
	if call.Provider.ID() != "custom_quic" {
		t.Fatalf("unexpected provider resolved: %s", call.Provider.ID())
	}

	// Wire version mismatch rejected per-provider.
	badWire := `{"version":1,"generation":1,"network_epoch":0,"binding_id":"b3","provider":"custom_quic","wire_version":2,"deadline_ms":1000,"parameters":{}}`
	if _, terr := reg.ParseAndValidate(badWire); terr == nil || terr.Kind != contract.ErrKindUnsupportedWire {
		t.Fatalf("expected unsupported_wire_version, got %+v", terr)
	}

	// Runtime kill-switch disables an active provider cleanly.
	reg.SetDisabled("custom_quic", true)
	if _, terr := reg.ParseAndValidate(customReq); terr == nil || terr.Kind != contract.ErrKindProviderDisabled {
		t.Fatalf("expected provider_disabled after SetDisabled, got %+v", terr)
	}
	if got := reg.ActiveProviderIDs(); !reflect.DeepEqual(got, []string{"legacy_sfu"}) {
		t.Fatalf("expected only legacy_sfu active after kill-switch, got %v", got)
	}
}

func TestDefaultRegistryExposesBuiltInProviders(t *testing.T) {
	t.Setenv("FRACTURE_DISABLED_PROVIDERS", "")
	reg := Default()
	if got := reg.ActiveProviderIDs(); !reflect.DeepEqual(got, []string{"vk_turn", "telemost_sfu"}) {
		t.Fatalf("unexpected default providers: %v", got)
	}
	if got := reg.SupportedWires(); !reflect.DeepEqual(got, []int{1, 2}) {
		t.Fatalf("unexpected default wires: %v", got)
	}
}
