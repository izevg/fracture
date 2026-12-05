package icesignaling

import (
	"crypto/mlkem"
	"encoding/base64"
	"encoding/json"
	"net"
	"slices"
	"strconv"
	"strings"

	"fracture.local/relay/contract"
	"fracture.local/relay/ports"
	"github.com/google/uuid"
)

const (
	// ProviderID is the canonical wire identifier for the VK TURN relay provider.
	ProviderID = "vk_turn"
	// WireVersionV1 is the legacy bootstrap-token wire version.
	WireVersionV1 = 1
	// WireVersionCredentials carries operator/user-supplied TURN authorization.
	WireVersionCredentials = 2
)

// TurnableRouteV087 describes one route inside TurnableRelayClientV087.
type TurnableRouteV087 struct {
	RouteID   string `json:"route_id"`
	Socket    string `json:"socket"`
	Transport string `json:"transport,omitempty"`
}

// TurnableRelayClientV087 restricts Turnable client configs to the relay schema.
type TurnableRelayClientV087 struct {
	Type       string              `json:"type"`
	PlatformID string              `json:"platform_id"`
	UserUUID   string              `json:"user_uuid"`
	CallID     string              `json:"call_id"`
	Routes     []TurnableRouteV087 `json:"routes"`
	Name       string              `json:"name,omitempty"`
	Ports      string              `json:"ports,omitempty"`
	Gateway    string              `json:"gateway"`
	Proto      string              `json:"proto"`
	Cloak      string              `json:"cloak,omitempty"`
	Peers      int                 `json:"peers"`
	Encryption string              `json:"encryption,omitempty"`
	PubKey     string              `json:"pub_key"`
	Mask       string              `json:"mask,omitempty"`
}

// TurnCredentials holds short-lived TURN allocation credentials minted via VK Calls API.
type TurnCredentials struct {
	Address        string   `json:"address"`
	ExtraAddresses []string `json:"extra_addresses,omitempty"`
	Username       string   `json:"username"`
	Password       string   `json:"password"`
	ExpiresAt      int64    `json:"expires_at"`
}

func (c *TurnCredentials) addresses() []string {
	return slices.Concat([]string{c.Address}, c.ExtraAddresses)
}

// Parameters is the validated parameter block for provider "vk_turn".
type Parameters struct {
	TurnableClient  TurnableRelayClientV087 `json:"turnable_client"`
	TurnCredentials *TurnCredentials        `json:"turn_credentials,omitempty"`
}

// ParseParams strictly validates VK TURN parameters for wireVersion (1 or 2).
func ParseParams(wireVersion int, raw json.RawMessage) (*Parameters, *contract.TypedError) {
	credentialed := wireVersion == WireVersionCredentials
	if wireVersion != WireVersionV1 && !credentialed {
		return nil, &contract.TypedError{
			Kind:   contract.ErrKindUnsupportedWire,
			Reason: "unsupported ICE signaling wire version",
		}
	}

	var p Parameters
	if err := ports.DecodeStrictJSON(raw, &p); err != nil {
		return nil, ports.InvalidRequest("invalid ICE signaling parameter schema")
	}
	if credentialed != (p.TurnCredentials != nil) {
		return nil, ports.InvalidRequest("relay credentials are required only for ICE signaling wire version 2")
	}
	if credentialed && !p.TurnCredentials.validateAndDeduplicate() {
		return nil, ports.InvalidRequest("invalid relay credentials")
	}

	c := p.TurnableClient
	if c.Type != "relay" {
		return nil, ports.InvalidRequest("turnable_client.type must be relay")
	}
	if c.PlatformID != "vk.com" {
		return nil, ports.InvalidRequest("invalid platform for the ICE signaling channel")
	}
	if ports.HasURLOrControlChars(c.CallID) || strings.TrimSpace(c.CallID) == "" {
		return nil, ports.InvalidRequest("invalid turnable_client.call_id")
	}
	if _, err := uuid.Parse(c.UserUUID); err != nil {
		return nil, ports.InvalidRequest("invalid turnable_client.user_uuid")
	}
	if err := ports.ValidateHostPort(c.Gateway); err != nil {
		return nil, ports.InvalidRequest("invalid turnable_client.gateway")
	}
	if err := validateMLKEMPubKey(c.PubKey); err != nil {
		return nil, ports.InvalidRequest("invalid turnable_client.pub_key")
	}
	if c.Peers < 1 || c.Peers > 64 {
		return nil, ports.InvalidRequest("turnable_client.peers out of range")
	}
	if !isAllowedPortsField(c.Ports) {
		return nil, ports.InvalidRequest("turnable_client.ports must be empty or 0")
	}
	switch c.Proto {
	case "dtls", "srtp":
	case "none":
		if credentialed {
			return nil, ports.InvalidRequest("ICE signaling requires authenticated transport when using credentials")
		}
	default:
		return nil, ports.InvalidRequest("invalid turnable_client.proto")
	}
	switch c.Mask {
	case "", "on", "off":
	default:
		return nil, ports.InvalidRequest("invalid turnable_client.mask")
	}

	if len(c.Routes) != 1 {
		return nil, ports.InvalidRequest("turnable_client.routes must contain exactly one route")
	}
	r := c.Routes[0]
	if strings.TrimSpace(r.RouteID) == "" || ports.HasURLOrControlChars(r.RouteID) {
		return nil, ports.InvalidRequest("invalid route_id")
	}
	if r.Socket != "tcp" {
		return nil, ports.InvalidRequest("route socket must be tcp")
	}
	transport := r.Transport
	if transport == "" {
		transport = "mpath"
	}
	switch transport {
	case "mpath", "kcp", "sctp":
	default:
		return nil, ports.InvalidRequest("invalid tcp route transport")
	}
	switch c.Encryption {
	case "handshake", "full":
	case "":
		if credentialed || transport != "mpath" {
			return nil, ports.InvalidRequest("encryption required for non-mpath route")
		}
	default:
		return nil, ports.InvalidRequest("invalid turnable_client.encryption")
	}

	return &p, nil
}

func (c *TurnCredentials) validateAndDeduplicate() bool {
	primary := turnAddressKey(c.Address)
	if c.ExpiresAt <= 0 || primary == "" {
		return false
	}
	for _, s := range []string{c.Username, c.Password} {
		if strings.TrimSpace(s) == "" || strings.IndexFunc(s, func(r rune) bool {
			return r < 0x20 || r == 0x7f
		}) != -1 {
			return false
		}
	}
	seen := map[string]struct{}{primary: {}}
	extras := c.ExtraAddresses[:0]
	for _, address := range c.ExtraAddresses {
		key := turnAddressKey(address)
		if key == "" {
			return false
		}
		if _, ok := seen[key]; !ok {
			seen[key] = struct{}{}
			extras = append(extras, address)
		}
	}
	c.ExtraAddresses = extras
	return true
}

func turnAddressKey(address string) string {
	if ports.ValidateHostPort(address) != nil {
		return ""
	}
	host, port, _ := net.SplitHostPort(address)
	if ip := net.ParseIP(host); ip != nil {
		host = ip.String()
	} else if strings.IndexFunc(host, func(r rune) bool {
		return !(r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' || r >= '0' && r <= '9' || r == '.' || r == '-')
	}) != -1 {
		return ""
	} else {
		host = strings.ToLower(host)
	}
	portNumber, _ := strconv.Atoi(port)
	return net.JoinHostPort(host, strconv.Itoa(portNumber))
}

func validateMLKEMPubKey(b64 string) error {
	raw, err := base64.StdEncoding.DecodeString(b64)
	if err != nil {
		return err
	}
	_, err = mlkem.NewEncapsulationKey768(raw)
	return err
}

func isAllowedPortsField(portsField string) bool {
	p := strings.TrimSpace(portsField)
	return p == "" || p == "0"
}
