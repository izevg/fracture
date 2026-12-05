// Package registry holds the registered bypass provider adapters and enforces
// provider lifecycle policies (active, deprecated, disabled) and wire-version gates.
package registry

import (
	"fmt"
	"slices"
	"sort"
	"sync"

	"fracture.local/relay/contract"
	"fracture.local/relay/ports"
)

// ValidatedCall binds a validated generic request envelope to its resolved Provider
// adapter and decoded provider-specific parameters.
type ValidatedCall struct {
	Request  *contract.Request
	Provider ports.Provider
	Params   any
}

// Registry maps canonical provider IDs to concrete ports.Provider adapters.
// Retiring or kill-switching a bypass is a single lifecycle change in Registry without
// touching session orchestration or the wire envelope.
type Registry struct {
	mu        sync.RWMutex
	order     []string
	providers map[string]ports.Provider
	disabled  map[string]bool
}

// New constructs a Registry from the given Provider adapters in registration order.
func New(providers ...ports.Provider) *Registry {
	r := &Registry{
		providers: make(map[string]ports.Provider, len(providers)),
		disabled:  make(map[string]bool),
	}
	for _, p := range providers {
		if p == nil {
			continue
		}
		id := p.ID()
		if _, exists := r.providers[id]; !exists {
			r.order = append(r.order, id)
		}
		r.providers[id] = p
	}
	return r
}

// SetDisabled toggles an operational kill-switch for providerID without removing the adapter.
func (r *Registry) SetDisabled(providerID string, disabled bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if disabled {
		r.disabled[providerID] = true
	} else {
		delete(r.disabled, providerID)
	}
}

// Lookup resolves providerID and rejects unknown or disabled providers with typed errors.
func (r *Registry) Lookup(providerID string) (ports.Provider, *contract.TypedError) {
	r.mu.RLock()
	p, ok := r.providers[providerID]
	forceDisabled := r.disabled[providerID]
	r.mu.RUnlock()

	if !ok {
		return nil, &contract.TypedError{
			Kind:   contract.ErrKindUnsupportedProvider,
			Reason: "unsupported provider",
		}
	}
	if forceDisabled || p.Lifecycle() == ports.LifecycleDisabled {
		return nil, &contract.TypedError{
			Kind:   contract.ErrKindProviderDisabled,
			Reason: "provider is disabled",
		}
	}
	return p, nil
}

// ParseAndValidate validates the generic Prepare envelope, resolves the provider adapter,
// enforces its lifecycle and wire_version policy, and decodes provider-specific parameters.
func (r *Registry) ParseAndValidate(raw string) (*ValidatedCall, *contract.TypedError) {
	req, terr := contract.ParseAndValidateEnvelope(raw)
	if terr != nil {
		return nil, terr
	}

	prov, terr := r.Lookup(req.Provider)
	if terr != nil {
		return nil, terr
	}

	if !slices.Contains(prov.Wires(), req.WireVersion) {
		return nil, &contract.TypedError{
			Kind:   contract.ErrKindUnsupportedWire,
			Reason: fmt.Sprintf("unsupported wire_version %d", req.WireVersion),
		}
	}

	params, terr := prov.ParseParams(req.WireVersion, req.Parameters)
	if terr != nil {
		return nil, terr
	}

	return &ValidatedCall{
		Request:  req,
		Provider: prov,
		Params:   params,
	}, nil
}

// ActiveProviderIDs returns registered provider IDs that are not disabled, in registration order.
func (r *Registry) ActiveProviderIDs() []string {
	r.mu.RLock()
	defer r.mu.RUnlock()

	out := make([]string, 0, len(r.order))
	for _, id := range r.order {
		p := r.providers[id]
		if r.disabled[id] || p.Lifecycle() == ports.LifecycleDisabled {
			continue
		}
		out = append(out, id)
	}
	return out
}

// SupportedWires returns the sorted unique set of wire versions across all enabled providers.
func (r *Registry) SupportedWires() []int {
	r.mu.RLock()
	defer r.mu.RUnlock()

	seen := make(map[int]struct{})
	for _, id := range r.order {
		p := r.providers[id]
		if r.disabled[id] || p.Lifecycle() == ports.LifecycleDisabled {
			continue
		}
		for _, w := range p.Wires() {
			seen[w] = struct{}{}
		}
	}
	out := make([]int, 0, len(seen))
	for w := range seen {
		out = append(out, w)
	}
	sort.Ints(out)
	return out
}
