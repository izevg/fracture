package icesignaling

import (
	"crypto/mlkem"
	"encoding/base64"
	"encoding/json"
	"slices"
	"strings"
	"testing"
	"time"

	"fracture.local/relay/contract"
)

func testMLKEMPubKeyB64(t *testing.T) string {
	t.Helper()
	dk, err := mlkem.GenerateKey768()
	if err != nil {
		t.Fatalf("mlkem keygen: %v", err)
	}
	return base64.StdEncoding.EncodeToString(dk.EncapsulationKey().Bytes())
}

func validVKParamsMap(t *testing.T) map[string]any {
	t.Helper()
	return map[string]any{
		"turnable_client": map[string]any{
			"type":        "relay",
			"platform_id": "vk.com",
			"user_uuid":   "11111111-1111-4111-8111-111111111111",
			"call_id":     "secret-call-id",
			"gateway":     "203.0.113.10:26000",
			"proto":       "dtls",
			"peers":       1,
			"encryption":  "handshake",
			"pub_key":     testMLKEMPubKeyB64(t),
			"routes": []map[string]any{
				{"route_id": "xray-in", "socket": "tcp", "transport": "mpath"},
			},
		},
	}
}

func TestParseParamsValidV1(t *testing.T) {
	raw, _ := json.Marshal(validVKParamsMap(t))
	parsed, terr := ParseParams(WireVersionV1, raw)
	if terr != nil {
		t.Fatalf("expected valid VK params, got %v", terr)
	}
	if parsed.TurnableClient.PlatformID != "vk.com" {
		t.Fatalf("unexpected parsed VK state: %+v", parsed)
	}
}

func TestCredentialedVKWireRequiresValidTURNParameters(t *testing.T) {
	params := validVKParamsMap(t)
	credential := map[string]any{
		"address":    "turn.example.invalid:3478",
		"username":   "test-user",
		"password":   "test-password",
		"expires_at": time.Now().Add(time.Minute).Unix(),
	}
	params["turn_credentials"] = credential
	raw, _ := json.Marshal(params)
	if _, failure := ParseParams(WireVersionCredentials, raw); failure != nil {
		t.Fatalf("valid credentialed request was refused: %v", failure)
	}

	credential["address"] = "turns://test-password@turn.example.invalid:5349"
	raw, _ = json.Marshal(params)
	if _, failure := ParseParams(WireVersionCredentials, raw); failure == nil || strings.Contains(failure.Error(), "test-password") {
		t.Fatal("invalid TURN address must be refused without exposing its content")
	}

	delete(params, "turn_credentials")
	raw, _ = json.Marshal(params)
	if _, failure := ParseParams(WireVersionCredentials, raw); failure == nil {
		t.Fatal("credentialed wire requires TURN credentials")
	}
}

func TestCredentialedVKWireKeepsUniqueTURNAddressesInOrder(t *testing.T) {
	params := validVKParamsMap(t)
	credential := map[string]any{
		"address":         "turn.example.invalid:3478",
		"extra_addresses": []string{"TURN.example.invalid:3478", "[2001:0db8::1]:3478", "[2001:db8::1]:3478", "192.0.2.2:3478"},
		"username":        "test-user",
		"password":        "test-password",
		"expires_at":      time.Now().Add(time.Minute).Unix(),
	}
	params["turn_credentials"] = credential
	raw, _ := json.Marshal(params)

	parsed, failure := ParseParams(WireVersionCredentials, raw)
	if failure != nil {
		t.Fatalf("valid TURN pool was refused: %v", failure)
	}
	hooks := buildTurnableNetHooks(nil, nil, parsed.TurnCredentials)
	var addresses []string
	for _, endpoint := range hooks.ExplicitTURN {
		addresses = append(addresses, endpoint.Address)
		if endpoint.Username != credential["username"] || endpoint.Password != credential["password"] {
			t.Fatal("TURN endpoint did not receive credentials")
		}
	}
	if want := []string{"turn.example.invalid:3478", "[2001:0db8::1]:3478", "192.0.2.2:3478"}; !slices.Equal(addresses, want) {
		t.Fatalf("explicit TURN endpoints = %v, want %v", addresses, want)
	}
}

func TestCredentialedVKWireRejectsInvalidExtraTURNAddresses(t *testing.T) {
	for _, invalid := range []string{"", "turns://test-password@turn.example.invalid:5349", "turn.example.invalid:0", "bad host:3478"} {
		params := validVKParamsMap(t)
		params["turn_credentials"] = map[string]any{
			"address":         "turn.example.invalid:3478",
			"extra_addresses": []string{"192.0.2.2:3478", invalid},
			"username":        "test-user",
			"password":        "test-password",
			"expires_at":      time.Now().Add(time.Minute).Unix(),
		}
		raw, _ := json.Marshal(params)

		_, failure := ParseParams(WireVersionCredentials, raw)

		if failure == nil || failure.Kind != contract.ErrKindInvalidRequest || failure.Reason != "invalid relay credentials" {
			t.Fatalf("expected redacted credential validation failure for %q, got %v", invalid, failure)
		}
	}
}

func TestParseParamsRejectsUnsafeInputsAndRedactsSecrets(t *testing.T) {
	cases := []struct {
		name   string
		wire   int
		mutate func(m map[string]any)
		kind   string
	}{
		{
			name:   "unsupported_wire",
			wire:   99,
			mutate: func(_ map[string]any) {},
			kind:   contract.ErrKindUnsupportedWire,
		},
		{
			name: "non_relay_type",
			wire: WireVersionV1,
			mutate: func(m map[string]any) {
				m["turnable_client"].(map[string]any)["type"] = "direct"
			},
			kind: contract.ErrKindInvalidRequest,
		},
		{
			name: "subscription_url_in_call_id",
			wire: WireVersionV1,
			mutate: func(m map[string]any) {
				m["turnable_client"].(map[string]any)["call_id"] = "https://panel.example/sub/token"
			},
			kind: contract.ErrKindInvalidRequest,
		},
		{
			name: "arbitrary_listen_port",
			wire: WireVersionV1,
			mutate: func(m map[string]any) {
				m["turnable_client"].(map[string]any)["ports"] = "1080"
			},
			kind: contract.ErrKindInvalidRequest,
		},
		{
			name: "udp_route_rejected",
			wire: WireVersionV1,
			mutate: func(m map[string]any) {
				m["turnable_client"].(map[string]any)["routes"] = []map[string]any{{"route_id": "r1", "socket": "udp", "transport": "mpath"}}
			},
			kind: contract.ErrKindInvalidRequest,
		},
		{
			name: "multiple_routes_rejected",
			wire: WireVersionV1,
			mutate: func(m map[string]any) {
				m["turnable_client"].(map[string]any)["routes"] = []map[string]any{
					{"route_id": "r1", "socket": "tcp", "transport": "mpath"},
					{"route_id": "r2", "socket": "tcp", "transport": "mpath"},
				}
			},
			kind: contract.ErrKindInvalidRequest,
		},
		{
			name: "unknown_field_rejected",
			wire: WireVersionV1,
			mutate: func(m map[string]any) {
				m["turnable_client"].(map[string]any)["subscription_url"] = "https://bad.example"
			},
			kind: contract.ErrKindInvalidRequest,
		},
		{
			name: "bad_pub_key_rejected",
			wire: WireVersionV1,
			mutate: func(m map[string]any) {
				m["turnable_client"].(map[string]any)["pub_key"] = base64.StdEncoding.EncodeToString([]byte("short"))
			},
			kind: contract.ErrKindInvalidRequest,
		},
		{
			name: "none_transport_rejected",
			wire: WireVersionV1,
			mutate: func(m map[string]any) {
				m["turnable_client"].(map[string]any)["routes"] = []map[string]any{{"route_id": "r1", "socket": "tcp", "transport": "none"}}
			},
			kind: contract.ErrKindInvalidRequest,
		},
		{
			name: "turn_fixture_in_manifest_rejected",
			wire: WireVersionV1,
			mutate: func(m map[string]any) {
				m["turn_fixture"] = map[string]any{
					"address":  "127.0.0.1:3478",
					"username": "u",
					"password": "super-secret-turn-password",
				}
			},
			kind: contract.ErrKindInvalidRequest,
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			m := validVKParamsMap(t)
			tc.mutate(m)
			raw, _ := json.Marshal(m)
			_, terr := ParseParams(tc.wire, raw)
			if terr == nil {
				t.Fatalf("expected error for %s", tc.name)
			}
			if terr.Kind != tc.kind {
				t.Fatalf("expected kind %s, got %s (%s)", tc.kind, terr.Kind, terr.Reason)
			}
			msg := terr.Error()
			for _, secret := range []string{"super-secret-turn-password", "secret-call-id", "11111111-1111-4111-8111-111111111111", "https://panel.example/sub/token"} {
				if strings.Contains(msg, secret) {
					t.Fatalf("error leaked secret %q: %s", secret, msg)
				}
			}
		})
	}
}

func TestParseParamsFixtureV1Compat(t *testing.T) {
	m := validVKParamsMap(t)
	tc := m["turnable_client"].(map[string]any)
	tc["name"] = "node-a"
	tc["peers"] = 8
	tc["cloak"] = "none"
	tc["mask"] = "on"
	raw, _ := json.Marshal(m)
	parsed, terr := ParseParams(WireVersionV1, raw)
	if terr != nil {
		t.Fatalf("fixture_v1 vk_turn rejected: %v", terr)
	}
	if parsed.TurnableClient.Name != "node-a" || parsed.TurnableClient.Cloak != "none" || parsed.TurnableClient.Mask != "on" || parsed.TurnableClient.Peers != 8 {
		t.Fatalf("optional fields dropped: %+v", parsed.TurnableClient)
	}
}
