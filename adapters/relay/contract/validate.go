package contract

import (
	"bytes"
	"encoding/json"
	"fmt"
	"net"
	"strconv"
	"strings"
)

// ParseAndValidateEnvelope strictly validates the provider-agnostic Prepare JSON envelope.
// Provider-specific wire versions and parameters are validated by the Provider adapter in registry/.
// Error messages never echo secret values.
func ParseAndValidateEnvelope(raw string) (*Request, *TypedError) {
	trimmed := strings.TrimSpace(raw)
	if trimmed == "" {
		return nil, invalidReq("empty request")
	}
	if len(trimmed) > MaxPipeFrameBytes {
		return nil, invalidReq("request exceeds 1 MiB limit")
	}

	var req Request
	if err := decodeStrictJSON([]byte(trimmed), &req); err != nil {
		return nil, invalidReq("malformed request json")
	}

	if req.Version != ContractVersion {
		return nil, invalidReq(fmt.Sprintf("unsupported contract version %d", req.Version))
	}
	if req.Generation <= 0 {
		return nil, invalidReq("generation must be positive")
	}
	if req.NetworkEpoch < 0 {
		return nil, invalidReq("network_epoch must be non-negative")
	}
	if !isValidID(req.BindingID) {
		return nil, invalidReq("invalid binding_id")
	}
	if !isValidID(req.Provider) {
		return nil, &TypedError{Kind: ErrKindUnsupportedProvider, Reason: "unsupported provider"}
	}
	if req.WireVersion <= 0 {
		return nil, &TypedError{
			Kind:   ErrKindUnsupportedWire,
			Reason: fmt.Sprintf("unsupported wire_version %d", req.WireVersion),
		}
	}
	if req.DeadlineMS <= 0 {
		return nil, invalidReq("deadline_ms must be positive")
	}
	if req.PhysicalIfIndex < 0 {
		return nil, invalidReq("physical_ifindex must be non-negative")
	}
	for _, r := range req.ResolverAddrs {
		if err := validateNumericHostPort(r); err != nil {
			return nil, invalidReq("invalid resolver_addrs entry")
		}
	}
	if len(req.Parameters) == 0 || string(bytes.TrimSpace(req.Parameters)) == "null" {
		return nil, invalidReq("parameters object is required")
	}

	return &req, nil
}

func decodeStrictJSON(raw []byte, dst any) error {
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields()
	if err := dec.Decode(dst); err != nil {
		return err
	}
	if dec.More() {
		return fmt.Errorf("trailing json data")
	}
	var extra any
	if err := dec.Decode(&extra); err == nil {
		return fmt.Errorf("trailing json token")
	}
	return nil
}

func isValidID(s string) bool {
	if len(s) == 0 || len(s) > 64 {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-' || c == '_') {
			return false
		}
	}
	return true
}

func validateNumericHostPort(hp string) error {
	if hp == "" || strings.ContainsAny(hp, " \t\r\n\\") || strings.Contains(hp, "://") {
		return fmt.Errorf("invalid host:port")
	}
	host, portStr, err := net.SplitHostPort(hp)
	if err != nil || strings.TrimSpace(host) == "" {
		return fmt.Errorf("expected host:port")
	}
	port, err := strconv.Atoi(portStr)
	if err != nil || port < 1 || port > 65535 {
		return fmt.Errorf("invalid port")
	}
	if ip := net.ParseIP(strings.Trim(host, "[]")); ip == nil {
		return fmt.Errorf("resolver host must be numeric IP literal")
	}
	return nil
}

func invalidReq(reason string) *TypedError {
	return &TypedError{Kind: ErrKindInvalidRequest, Reason: reason}
}
