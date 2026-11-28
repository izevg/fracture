package contract

import (
	"crypto/tls"
	"encoding/json"
	"fmt"
)

const (
	// ContractVersion is the frozen control & mobile wire contract version.
	ContractVersion = 1
	// WireVersion is the frozen provider binding wire version.
	WireVersion = 1
	// VKCredentialsWireVersion carries operator-supplied TURN authorization.
	VKCredentialsWireVersion = 2
	// MaxPipeFrameBytes caps stdin/stdout JSON-line frames at 1 MiB.
	MaxPipeFrameBytes = 1 << 20

	ProviderVKTurn      = "vk_turn"
	ProviderTelemostSFU = "telemost_sfu"

	PhasePreparing = "preparing"
	PhaseReady     = "ready"
	PhaseFailed    = "failed"
	PhaseLost      = "lost"
	PhaseStopped   = "stopped"

	EventPreparing       = "preparing"
	EventReady           = "ready"
	EventFailed          = "failed"
	EventLost            = "lost"
	EventStopped         = "stopped"
	EventAccepted        = "accepted"
	EventHello           = "hello"
	EventEndpointPending = "endpoint_pending"

	ErrKindInvalidRequest       = "invalid_request"
	ErrKindUnsupportedProvider  = "unsupported_provider"
	ErrKindUnsupportedWire      = "unsupported_wire_version"
	ErrKindDNSFailed            = "dns_failed"
	ErrKindBootstrapUnavailable = "bootstrap_unavailable"
	ErrKindTransportFailed      = "transport_failed"
	ErrKindPeerIncompatible     = "peer_incompatible"
	ErrKindEndpointBlocked      = "endpoint_blocked"
	ErrKindCanceled             = "canceled"
	ErrKindDeadlineExceeded     = "deadline_exceeded"
	ErrKindInternal             = "internal_error"
)

// Request matches the frozen Rust -> Go Prepare envelope.
type Request struct {
	Version                 int             `json:"version"`
	Generation              int64           `json:"generation"`
	NetworkEpoch            int64           `json:"network_epoch"`
	BindingID               string          `json:"binding_id"`
	Provider                string          `json:"provider"`
	WireVersion             int             `json:"wire_version"`
	Parameters              json.RawMessage `json:"parameters"`
	DeadlineMS              int64           `json:"deadline_ms"`
	PhysicalIfIndex         int             `json:"physical_ifindex,omitempty"`
	RequireEndpointApproval bool            `json:"require_endpoint_approval,omitempty"`
	ResolverAddrs           []string        `json:"resolver_addrs,omitempty"`
}

// Event is emitted on mobile Events.OnEvent and desktop stdout JSON lines.
// No secrets or raw provider parameters are ever serialized here.
type Event struct {
	Version           int      `json:"version"`
	Lease             int64    `json:"lease,omitempty"`
	Generation        int64    `json:"generation"`
	NetworkEpoch      int64    `json:"network_epoch"`
	Kind              string   `json:"kind"`
	Phase             string   `json:"phase,omitempty"`
	LoopbackPort      int      `json:"loopback_port,omitempty"`
	PhysicalEndpoints []string `json:"physical_endpoints,omitempty"`
	ErrorKind         string   `json:"error_kind,omitempty"`
	LastPhase         string   `json:"last_phase,omitempty"`
	Reason            string   `json:"reason,omitempty"`
	EndpointID        string   `json:"endpoint_id,omitempty"`
	EndpointIP        string   `json:"endpoint_ip,omitempty"`
}

// HelloResponse is emitted in response to {"op":"hello"} on the desktop pipe.
type HelloResponse struct {
	Version      int      `json:"version"`
	Kind         string   `json:"kind"`
	Providers    []string `json:"providers"`
	Wires        []int    `json:"wires"`
	TunSupported bool     `json:"tun_supported"`
}

// PipeCommand is one stdin JSON-line frame received by the desktop sidecar.
type PipeCommand struct {
	Op         string          `json:"op"`
	Request    json.RawMessage `json:"request,omitempty"`
	Lease      int64           `json:"lease,omitempty"`
	EndpointID string          `json:"endpoint_id,omitempty"`
	Reason     string          `json:"reason,omitempty"`
}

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

// VKTurnParameters is the validated parameter block for provider "vk_turn".
type VKTurnParameters struct {
	TurnableClient  TurnableRelayClientV087 `json:"turnable_client"`
	TurnCredentials *VKTurnCredentials      `json:"turn_credentials,omitempty"`
}

type VKTurnCredentials struct {
	Address   string `json:"address"`
	Username  string `json:"username"`
	Password  string `json:"password"`
	ExpiresAt int64  `json:"expires_at"`
}

// TelemostSFUParameters is the validated parameter block for provider "telemost_sfu".
type TelemostSFUParameters struct {
	RoomURI           string `json:"room_uri"`
	CreatorSPKISHA256 string `json:"creator_spki_sha256"`
	ClientCertPEM     string `json:"client_cert_pem"`
	ClientKeyPEM      string `json:"client_key_pem"`
}

// ValidatedRequest holds parsed, verified, secret-isolated inputs for one lease.
type ValidatedRequest struct {
	Request
	VK       *VKTurnParameters
	Telemost *TelemostParsed
}

// TelemostParsed holds parsed Telemost parameters and pre-validated TLS key pair.
type TelemostParsed struct {
	Params    TelemostSFUParameters
	ClientKey tls.Certificate
}

// TypedError carries a bounded error_kind and a redacted message free of secrets.
type TypedError struct {
	Kind   string
	Reason string
	Err    error
}

func (e *TypedError) Error() string {
	if e.Reason != "" {
		return fmt.Sprintf("%s: %s", e.Kind, e.Reason)
	}
	return e.Kind
}

func (e *TypedError) Unwrap() error { return e.Err }
