package webrtcsignaling

import (
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"fmt"
	"net/url"
	"strings"

	"fracture.local/relay/contract"
	"fracture.local/relay/ports"
)

const (
	// ProviderID is the canonical wire identifier for the Yandex Telemost SFU relay provider.
	ProviderID = "telemost_sfu"
	// WireVersionV1 is the frozen wire version for Telemost mTLS streams.
	WireVersionV1 = 1
)

// Parameters is the validated parameter block for provider "telemost_sfu".
type Parameters struct {
	RoomURI           string `json:"room_uri"`
	CreatorSPKISHA256 string `json:"creator_spki_sha256"`
	ClientCertPEM     string `json:"client_cert_pem"`
	ClientKeyPEM      string `json:"client_key_pem"`
}

// Parsed holds parsed Telemost parameters and pre-validated TLS key pair.
type Parsed struct {
	Params    Parameters
	ClientKey tls.Certificate
}

// ParseParams strictly validates Telemost SFU parameters and parses the client mTLS keypair.
func ParseParams(wireVersion int, raw json.RawMessage) (*Parsed, *contract.TypedError) {
	if wireVersion != WireVersionV1 {
		return nil, &contract.TypedError{
			Kind:   contract.ErrKindUnsupportedWire,
			Reason: "unsupported WebRTC signaling wire version",
		}
	}
	var p Parameters
	if err := ports.DecodeStrictJSON(raw, &p); err != nil {
		return nil, ports.InvalidRequest("invalid WebRTC signaling parameter schema")
	}
	if err := ValidateRoomURI(p.RoomURI); err != nil {
		return nil, ports.InvalidRequest(err.Error())
	}
	if !ports.IsLowerHexDigest(p.CreatorSPKISHA256) {
		return nil, ports.InvalidRequest("invalid creator_spki_sha256 digest")
	}
	if strings.TrimSpace(p.ClientCertPEM) == "" || strings.TrimSpace(p.ClientKeyPEM) == "" {
		return nil, ports.InvalidRequest("client_cert_pem and client_key_pem are required")
	}
	cert, err := tls.X509KeyPair([]byte(p.ClientCertPEM), []byte(p.ClientKeyPEM))
	if err != nil {
		return nil, ports.InvalidRequest("invalid client_cert_pem/client_key_pem keypair")
	}
	if len(cert.Certificate) == 0 {
		return nil, ports.InvalidRequest("client_cert_pem has no certificate")
	}
	leaf, err := x509.ParseCertificate(cert.Certificate[0])
	if err != nil {
		return nil, ports.InvalidRequest("invalid client x509 certificate")
	}
	cert.Leaf = leaf
	return &Parsed{Params: p, ClientKey: cert}, nil
}

// ValidateRoomURI checks that a Telemost conference URI uses HTTPS on an exact
// official Yandex Telemost hostname with a non-empty room path and no userinfo/fragment.
func ValidateRoomURI(raw string) error {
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
