package contract

import (
	"encoding/json"
	"fmt"
)

const (
	// ContractVersion is the frozen control & mobile wire contract version.
	ContractVersion = 1
	// MaxPipeFrameBytes caps stdin/stdout JSON-line frames at 1 MiB.
	MaxPipeFrameBytes = 1 << 20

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
	ErrKindProviderDisabled     = "provider_disabled"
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
// Provider-specific parameter decoding is delegated to the registered Provider adapter.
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
