package contract

import (
	"bytes"
	"crypto/mlkem"
	"crypto/tls"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"net"
	"net/url"
	"strconv"
	"strings"

	"github.com/google/uuid"
)

// ParseAndValidateRequest strictly validates an incoming Prepare JSON payload.
// Error messages never echo secret values (passwords, keys, PEMs, UUIDs, call IDs, room URIs).
func ParseAndValidateRequest(raw string) (*ValidatedRequest, *TypedError) {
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
	credentialedVK := req.Provider == ProviderVKTurn && req.WireVersion == VKCredentialsWireVersion
	if req.WireVersion != WireVersion && !credentialedVK {
		return nil, &TypedError{
			Kind:   ErrKindUnsupportedWire,
			Reason: fmt.Sprintf("unsupported wire_version %d", req.WireVersion),
		}
	}
	if len(req.Parameters) == 0 || string(bytes.TrimSpace(req.Parameters)) == "null" {
		return nil, invalidReq("parameters object is required")
	}

	out := &ValidatedRequest{Request: req}
	switch req.Provider {
	case ProviderVKTurn:
		vkParams, terr := validateVKParameters(req.Parameters, credentialedVK)
		if terr != nil {
			return nil, terr
		}
		out.VK = vkParams
	case ProviderTelemostSFU:
		tmParsed, terr := validateTelemostParameters(req.Parameters)
		if terr != nil {
			return nil, terr
		}
		out.Telemost = tmParsed
	default:
		return nil, &TypedError{
			Kind:   ErrKindUnsupportedProvider,
			Reason: "unsupported provider",
		}
	}

	return out, nil
}

func validateVKParameters(raw json.RawMessage, credentialed bool) (*VKTurnParameters, *TypedError) {
	var p VKTurnParameters
	if err := decodeStrictJSON(raw, &p); err != nil {
		return nil, invalidReq("invalid vk_turn parameters schema")
	}
	if credentialed != (p.TurnCredentials != nil) {
		return nil, invalidReq("turn_credentials are required only for VK wire version 2")
	}
	if credentialed && !validVKTurnCredentials(p.TurnCredentials) {
		return nil, invalidReq("invalid turn_credentials")
	}

	c := p.TurnableClient
	if c.Type != "relay" {
		return nil, invalidReq("turnable_client.type must be relay")
	}
	if c.PlatformID != "vk.com" {
		return nil, invalidReq("turnable_client.platform_id must be vk.com")
	}
	if hasURLOrControlChars(c.CallID) || strings.TrimSpace(c.CallID) == "" {
		return nil, invalidReq("invalid turnable_client.call_id")
	}
	if _, err := uuid.Parse(c.UserUUID); err != nil {
		return nil, invalidReq("invalid turnable_client.user_uuid")
	}
	if err := validateHostPort(c.Gateway); err != nil {
		return nil, invalidReq("invalid turnable_client.gateway")
	}
	if err := validateMLKEMPubKey(c.PubKey); err != nil {
		return nil, invalidReq("invalid turnable_client.pub_key")
	}
	if c.Peers < 1 || c.Peers > 32 {
		return nil, invalidReq("turnable_client.peers out of range")
	}
	if !isAllowedPortsField(c.Ports) {
		return nil, invalidReq("turnable_client.ports must be empty or 0")
	}
	switch c.Proto {
	case "dtls", "srtp":
	case "none":
		if credentialed {
			return nil, invalidReq("credentialed VK requires authenticated transport")
		}
	default:
		return nil, invalidReq("invalid turnable_client.proto")
	}
	switch c.Mask {
	case "", "on", "off":
	default:
		return nil, invalidReq("invalid turnable_client.mask")
	}

	if len(c.Routes) != 1 {
		return nil, invalidReq("turnable_client.routes must contain exactly one route")
	}
	r := c.Routes[0]
	if strings.TrimSpace(r.RouteID) == "" || hasURLOrControlChars(r.RouteID) {
		return nil, invalidReq("invalid route_id")
	}
	if r.Socket != "tcp" {
		return nil, invalidReq("route socket must be tcp")
	}
	transport := r.Transport
	if transport == "" {
		transport = "mpath"
	}
	switch transport {
	case "mpath", "kcp", "sctp":
	default:
		return nil, invalidReq("invalid tcp route transport")
	}
	switch c.Encryption {
	case "handshake", "full":
	case "":
		if credentialed || transport != "mpath" {
			return nil, invalidReq("encryption required for non-mpath route")
		}
	default:
		return nil, invalidReq("invalid turnable_client.encryption")
	}

	return &p, nil
}

func validVKTurnCredentials(c *VKTurnCredentials) bool {
	if c.ExpiresAt <= 0 || validateHostPort(c.Address) != nil {
		return false
	}
	host, _, _ := net.SplitHostPort(c.Address)
	if net.ParseIP(host) == nil && strings.IndexFunc(host, func(r rune) bool {
		return !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '.' || r == '-')
	}) != -1 {
		return false
	}
	for _, s := range []string{c.Username, c.Password} {
		if strings.TrimSpace(s) == "" || strings.IndexFunc(s, func(r rune) bool {
			return r < 0x20 || r == 0x7f
		}) != -1 {
			return false
		}
	}
	return true
}

func validateTelemostParameters(raw json.RawMessage) (*TelemostParsed, *TypedError) {
	var p TelemostSFUParameters
	if err := decodeStrictJSON(raw, &p); err != nil {
		return nil, invalidReq("invalid telemost_sfu parameters schema")
	}
	if err := ValidateTelemostRoomURI(p.RoomURI); err != nil {
		return nil, invalidReq(err.Error())
	}
	if !isLowerHexDigest(p.CreatorSPKISHA256) {
		return nil, invalidReq("invalid creator_spki_sha256 digest")
	}
	if strings.TrimSpace(p.ClientCertPEM) == "" || strings.TrimSpace(p.ClientKeyPEM) == "" {
		return nil, invalidReq("client_cert_pem and client_key_pem are required")
	}
	cert, err := tls.X509KeyPair([]byte(p.ClientCertPEM), []byte(p.ClientKeyPEM))
	if err != nil {
		return nil, invalidReq("invalid client_cert_pem/client_key_pem keypair")
	}
	if len(cert.Certificate) == 0 {
		return nil, invalidReq("client_cert_pem has no certificate")
	}
	leaf, err := x509.ParseCertificate(cert.Certificate[0])
	if err != nil {
		return nil, invalidReq("invalid client x509 certificate")
	}
	cert.Leaf = leaf
	return &TelemostParsed{Params: p, ClientKey: cert}, nil
}

// ValidateTelemostRoomURI checks that a Telemost conference URI uses HTTPS on an exact
// official Yandex Telemost hostname with a non-empty room path and no userinfo/fragment.
func ValidateTelemostRoomURI(raw string) error {
	if raw == "" || strings.ContainsAny(raw, " \t\r\n\\") {
		return fmt.Errorf("invalid room_uri")
	}
	u, err := url.Parse(raw)
	if err != nil || u.Scheme != "https" || u.User != nil || u.Fragment != "" {
		return fmt.Errorf("room_uri must be https without userinfo or fragment")
	}
	host := strings.ToLower(u.Hostname())
	switch host {
	case "telemost.yandex.ru", "telemost.yandex.com", "telemost.360.yandex.ru":
	default:
		return fmt.Errorf("room_uri host is not allowed")
	}
	if u.Path == "" || u.Path == "/" {
		return fmt.Errorf("room_uri path is empty")
	}
	return nil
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

func isLowerHexDigest(s string) bool {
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

func hasURLOrControlChars(s string) bool {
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

func validateHostPort(hp string) error {
	if hp == "" || hasURLOrControlChars(hp) {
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

func validateNumericHostPort(hp string) error {
	if err := validateHostPort(hp); err != nil {
		return err
	}
	host, _, _ := net.SplitHostPort(hp)
	if ip := net.ParseIP(strings.Trim(host, "[]")); ip == nil {
		return fmt.Errorf("resolver host must be numeric IP literal")
	}
	return nil
}

func validateMLKEMPubKey(b64 string) error {
	raw, err := base64.StdEncoding.DecodeString(b64)
	if err != nil {
		return err
	}
	_, err = mlkem.NewEncapsulationKey768(raw)
	return err
}

func isAllowedPortsField(ports string) bool {
	p := strings.TrimSpace(ports)
	return p == "" || p == "0"
}

func invalidReq(reason string) *TypedError {
	return &TypedError{Kind: ErrKindInvalidRequest, Reason: reason}
}
