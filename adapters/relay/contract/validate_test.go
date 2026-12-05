package contract

import (
	"encoding/json"
	"strings"
	"testing"
)

func validEnvelopeJSON(t *testing.T) string {
	t.Helper()
	req := map[string]any{
		"version":       1,
		"generation":    7,
		"network_epoch": 2,
		"binding_id":    "pilot_vk_1",
		"provider":      "vk_turn",
		"wire_version":  1,
		"deadline_ms":   20000,
		"parameters":    map[string]any{"key": "value"},
	}
	b, _ := json.Marshal(req)
	return string(b)
}

func TestParseAndValidateEnvelopeValid(t *testing.T) {
	req, terr := ParseAndValidateEnvelope(validEnvelopeJSON(t))
	if terr != nil {
		t.Fatalf("expected valid envelope, got %v", terr)
	}
	if req.Provider != "vk_turn" || req.BindingID != "pilot_vk_1" || req.Generation != 7 {
		t.Fatalf("unexpected parsed envelope: %+v", req)
	}
}

func TestParseAndValidateEnvelopeRejectsMalformedInputs(t *testing.T) {
	cases := []struct {
		name   string
		mutate func(m map[string]any)
		kind   string
	}{
		{
			name:   "bad_version",
			mutate: func(m map[string]any) { m["version"] = 99 },
			kind:   ErrKindInvalidRequest,
		},
		{
			name:   "non_positive_generation",
			mutate: func(m map[string]any) { m["generation"] = 0 },
			kind:   ErrKindInvalidRequest,
		},
		{
			name:   "negative_epoch",
			mutate: func(m map[string]any) { m["network_epoch"] = -1 },
			kind:   ErrKindInvalidRequest,
		},
		{
			name:   "invalid_binding_id",
			mutate: func(m map[string]any) { m["binding_id"] = "bad/id" },
			kind:   ErrKindInvalidRequest,
		},
		{
			name:   "invalid_provider_id",
			mutate: func(m map[string]any) { m["provider"] = "" },
			kind:   ErrKindUnsupportedProvider,
		},
		{
			name:   "non_positive_wire",
			mutate: func(m map[string]any) { m["wire_version"] = 0 },
			kind:   ErrKindUnsupportedWire,
		},
		{
			name:   "missing_parameters",
			mutate: func(m map[string]any) { m["parameters"] = nil },
			kind:   ErrKindInvalidRequest,
		},
		{
			name:   "resolver_addrs_hostname_rejected",
			mutate: func(m map[string]any) { m["resolver_addrs"] = []string{"dns.google:53"} },
			kind:   ErrKindInvalidRequest,
		},
		{
			name:   "unknown_top_level_field",
			mutate: func(m map[string]any) { m["secret_extra"] = "do-not-echo" },
			kind:   ErrKindInvalidRequest,
		},
	}

	base := validEnvelopeJSON(t)
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			var m map[string]any
			if err := json.Unmarshal([]byte(base), &m); err != nil {
				t.Fatal(err)
			}
			tc.mutate(m)
			raw, _ := json.Marshal(m)
			_, terr := ParseAndValidateEnvelope(string(raw))
			if terr == nil {
				t.Fatalf("expected error for %s", tc.name)
			}
			if terr.Kind != tc.kind {
				t.Fatalf("expected kind %s, got %s (%s)", tc.kind, terr.Kind, terr.Reason)
			}
			if strings.Contains(terr.Error(), "do-not-echo") {
				t.Fatalf("error leaked unknown field value: %s", terr.Error())
			}
		})
	}
}
