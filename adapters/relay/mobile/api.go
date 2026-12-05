// Package mobile exposes gobind-compatible primitives for Fracture's Android VPN service.
package mobile

import (
	"encoding/json"
	"errors"
	"sync"

	"fracture.local/relay/contract"
	"fracture.local/relay/registry"
	"fracture.local/relay/session"
)

// NetworkHooks enforces Android VpnService.protect(fd) + Network.bindSocket and network-scoped DNS.
type NetworkHooks interface {
	ProtectAndBind(fd int64, networkEpoch int64) bool
	Resolve(host string, networkEpoch int64) (string, error) // JSON array of IP literals
}

// Events receives serialized JSON lifecycle events for a lease.
type Events interface {
	OnEvent(message string)
}

var (
	defaultOnce    sync.Once
	defaultManager *session.Manager
)

func manager() *session.Manager {
	defaultOnce.Do(func() {
		defaultManager = session.NewManager(registry.Default())
	})
	return defaultManager
}

// Prepare validates request, returns a positive local lease ID before starting network work,
// and streams JSON lifecycle events (preparing, ready, failed, lost) to events.OnEvent.
func Prepare(request string, hooks NetworkHooks, events Events) (int64, error) {
	return prepareWithManager(manager(), request, hooks, events)
}

func prepareWithManager(m *session.Manager, request string, hooks NetworkHooks, events Events) (int64, error) {
	if hooks == nil {
		return 0, errors.New("invalid_request: hooks are required")
	}
	if events == nil {
		return 0, errors.New("invalid_request: events callback is required")
	}
	return m.Prepare(
		request,
		hooks,
		nil,
		true,
		nil,
		func(ev contract.Event) {
			b, err := json.Marshal(ev)
			if err != nil {
				return
			}
			events.OnEvent(string(b))
		},
	)
}

// Stop closes the listener, active streams, and transport for lease. Idempotent.
func Stop(lease int64) error {
	return manager().Stop(lease)
}
