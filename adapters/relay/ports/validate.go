package ports

import (
	"bytes"
	"encoding/json"
	"fmt"
	"net"
	"strconv"
	"strings"

	"fracture.local/relay/contract"
)

// DecodeStrictJSON decodes a single JSON object rejecting unknown fields and trailing tokens.
func DecodeStrictJSON(raw []byte, dst any) error {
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

// IsValidID reports whether s is a non-empty bounded ASCII identifier ([A-Za-z0-9_-]{1,64}).
func IsValidID(s string) bool {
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

// IsLowerHexDigest reports whether s is a 64-character lowercase hex SHA-256 digest.
func IsLowerHexDigest(s string) bool {
	if len(s) != 64 {
		return false
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f')) {
			return false
		}
	}
	return true
}

// HasURLOrControlChars rejects URL schemes, spaces, backslashes, and ASCII control bytes.
func HasURLOrControlChars(s string) bool {
	if strings.Contains(s, "://") {
		return true
	}
	for i := 0; i < len(s); i++ {
		if s[i] < 0x20 || s[i] == 0x7f || s[i] == ' ' || s[i] == '\\' {
			return true
		}
	}
	return false
}

// ValidateHostPort checks that hp is a valid host:port string with port in 1..65535.
func ValidateHostPort(hp string) error {
	if hp == "" || HasURLOrControlChars(hp) {
		return fmt.Errorf("empty or invalid host:port")
	}
	host, portStr, err := net.SplitHostPort(hp)
	if err != nil || strings.TrimSpace(host) == "" {
		return fmt.Errorf("expected host:port")
	}
	port, err := strconv.Atoi(portStr)
	if err != nil || port < 1 || port > 65535 {
		return fmt.Errorf("invalid port")
	}
	return nil
}

// ValidateNumericHostPort checks that hp uses a numeric IP literal and valid port.
func ValidateNumericHostPort(hp string) error {
	if err := ValidateHostPort(hp); err != nil {
		return err
	}
	host, _, _ := net.SplitHostPort(hp)
	if ip := net.ParseIP(strings.Trim(host, "[]")); ip == nil {
		return fmt.Errorf("resolver host must be numeric IP literal")
	}
	return nil
}

// InvalidRequest constructs a redacted invalid_request TypedError.
func InvalidRequest(reason string) *contract.TypedError {
	return &contract.TypedError{Kind: contract.ErrKindInvalidRequest, Reason: reason}
}
