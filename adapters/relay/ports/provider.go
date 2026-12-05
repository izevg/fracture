// Package ports defines the hexagonal port interfaces for relay bypass providers.
// Concrete provider adapters live under providers/<id>/ and are wired only via registry/.
package ports

import (
	"context"
	"encoding/json"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"
)

// Lifecycle controls whether a registered bypass provider can start new leases.
type Lifecycle string

const (
	// LifecycleActive means the provider is healthy and selectable for new leases.
	LifecycleActive Lifecycle = "active"
	// LifecycleDeprecated means the provider still runs for existing configs while migrating off it.
	LifecycleDeprecated Lifecycle = "deprecated"
	// LifecycleDisabled means the provider is retired/kill-switched and refuses new leases with provider_disabled.
	LifecycleDisabled Lifecycle = "disabled"
)

// Session is an active provider runtime lease that can be stopped deterministically.
type Session interface {
	Stop() error
}

// Callbacks delivers asynchronous lease readiness and runtime loss notifications.
type Callbacks struct {
	OnReady func(loopbackPort int, endpoints []string)
	OnLost  func(errorKind string, reason string)
}

// Provider is the outbound hexagonal port implemented by each bypass transport adapter
// (e.g. vk_turn, telemost_sfu, or future providers).
type Provider interface {
	// ID returns the canonical wire identifier for this provider (e.g. "vk_turn").
	ID() string
	// Lifecycle returns the current operational status (active, deprecated, disabled).
	Lifecycle() Lifecycle
	// Wires returns the supported wire_version integers for this provider.
	Wires() []int
	// ParseParams strictly validates and decodes provider-specific parameters for wireVersion.
	// Returned error reasons must never echo secret material.
	ParseParams(wireVersion int, raw json.RawMessage) (any, *contract.TypedError)
	// Start opens the loopback listener and connects through the provider transport.
	// leaseCtx lives for the entire lease; prepCtx carries only the startup deadline_ms.
	Start(
		leaseCtx context.Context,
		prepCtx context.Context,
		req *contract.Request,
		params any,
		env *netenv.Env,
		cb Callbacks,
	) (Session, error)
}
