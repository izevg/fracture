package session

import (
	"context"
	"errors"
	"sync"
	"sync/atomic"
	"time"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"
	"fracture.local/relay/ports"
	"fracture.local/relay/registry"
)

// ProviderSession is an active provider runtime that can be stopped deterministically.
type ProviderSession = ports.Session

// StartFunc starts a provider session for a validated provider call.
// leaseCtx lives for the lifetime of the active lease until Stop/StopAll;
// prepCtx carries only the bounded startup deadline_ms.
type StartFunc func(
	leaseCtx context.Context,
	prepCtx context.Context,
	call *registry.ValidatedCall,
	env *netenv.Env,
	cb ports.Callbacks,
) (ports.Session, error)

// Manager owns active relay leases, enforces generation/deadline/stop lifecycles, and serializes events.
// It depends solely on ports + registry and never imports concrete bypass provider packages.
type Manager struct {
	nextLease atomic.Int64
	mu        sync.Mutex
	leases    map[int64]*leaseEntry
	reg       *registry.Registry
	starter   StartFunc
}

type leaseEntry struct {
	lease       int64
	generation  int64
	epoch       int64
	leaseCancel context.CancelFunc
	done        chan struct{}

	stopOnce sync.Once
	stopDone chan struct{}
	stopErr  error

	mu        sync.Mutex
	stopped   bool
	lastPhase string
	prov      ports.Session
	emitMu    sync.Mutex
	onEvent   func(contract.Event)
}

// NewManager creates a Manager backed by the supplied Provider Registry.
func NewManager(reg *registry.Registry) *Manager {
	return NewManagerWithStarter(reg, nil)
}

// NewManagerWithStarter creates a Manager with an injected provider starter (for testing).
func NewManagerWithStarter(reg *registry.Registry, starter StartFunc) *Manager {
	if reg == nil {
		reg = registry.New()
	}
	if starter == nil {
		starter = defaultStart
	}
	return &Manager{
		leases:  make(map[int64]*leaseEntry),
		reg:     reg,
		starter: starter,
	}
}

// Registry returns the provider registry bound to this Manager (used for capability discovery).
func (m *Manager) Registry() *registry.Registry {
	return m.reg
}

func defaultStart(
	leaseCtx context.Context,
	prepCtx context.Context,
	call *registry.ValidatedCall,
	env *netenv.Env,
	cb ports.Callbacks,
) (ports.Session, error) {
	return call.Provider.Start(leaseCtx, prepCtx, call.Request, call.Params, env, cb)
}

// Prepare validates rawRequest synchronously via the Registry, allocates a positive lease ID
// prior to network work, optionally invokes onAccepted with the lease metadata before emitting
// preparing/ready/failed, and launches the provider session asynchronously.
func (m *Manager) Prepare(
	rawRequest string,
	hooks netenv.Hooks,
	gate netenv.EndpointGate,
	requireHooks bool,
	onAccepted func(lease int64, generation int64, epoch int64),
	onEvent func(contract.Event),
) (int64, error) {
	call, terr := m.reg.ParseAndValidate(rawRequest)
	if terr != nil {
		return 0, terr
	}
	if requireHooks && hooks == nil {
		return 0, &contract.TypedError{Kind: contract.ErrKindInvalidRequest, Reason: "network hooks required"}
	}

	req := call.Request
	leaseID := m.nextLease.Add(1)
	leaseCtx, leaseCancel := context.WithCancel(context.Background())

	entry := &leaseEntry{
		lease:       leaseID,
		generation:  req.Generation,
		epoch:       req.NetworkEpoch,
		leaseCancel: leaseCancel,
		done:        make(chan struct{}),
		stopDone:    make(chan struct{}),
		lastPhase:   contract.PhasePreparing,
		onEvent:     onEvent,
	}

	m.mu.Lock()
	m.leases[leaseID] = entry
	m.mu.Unlock()

	if onAccepted != nil {
		onAccepted(leaseID, req.Generation, req.NetworkEpoch)
	}

	env := &netenv.Env{
		Hooks:           hooks,
		NetworkEpoch:    req.NetworkEpoch,
		PhysicalIfIndex: req.PhysicalIfIndex,
		ResolverAddrs:   req.ResolverAddrs,
		EndpointGate:    gate,
		RequireHooks:    requireHooks,
	}

	go m.runLease(leaseCtx, entry, call, env)
	return leaseID, nil
}

func (m *Manager) runLease(
	leaseCtx context.Context,
	entry *leaseEntry,
	call *registry.ValidatedCall,
	env *netenv.Env,
) {
	defer close(entry.done)

	prepCtx, prepCancel := context.WithTimeout(leaseCtx, time.Duration(call.Request.DeadlineMS)*time.Millisecond)
	defer prepCancel()

	entry.emit(contract.Event{
		Version:      contract.ContractVersion,
		Lease:        entry.lease,
		Generation:   entry.generation,
		NetworkEpoch: entry.epoch,
		Kind:         contract.EventPreparing,
		Phase:        contract.PhasePreparing,
	})

	if entry.isStopped() {
		return
	}

	var readyEmitted sync.Once
	prov, err := m.starter(
		leaseCtx,
		prepCtx,
		call,
		env,
		ports.Callbacks{
			OnReady: func(port int, endpoints []string) {
				readyEmitted.Do(func() {
					if entry.isStopped() {
						return
					}
					entry.mu.Lock()
					entry.lastPhase = contract.PhaseReady
					entry.mu.Unlock()
					entry.emit(contract.Event{
						Version:           contract.ContractVersion,
						Lease:             entry.lease,
						Generation:        entry.generation,
						NetworkEpoch:      entry.epoch,
						Kind:              contract.EventReady,
						Phase:             contract.PhaseReady,
						LoopbackPort:      port,
						PhysicalEndpoints: endpoints,
					})
				})
			},
			OnLost: func(errorKind string, reason string) {
				if entry.isStopped() {
					return
				}
				entry.emit(contract.Event{
					Version:      contract.ContractVersion,
					Lease:        entry.lease,
					Generation:   entry.generation,
					NetworkEpoch: entry.epoch,
					Kind:         contract.EventLost,
					Phase:        contract.PhaseLost,
					ErrorKind:    errorKind,
					LastPhase:    entry.currentPhase(),
					Reason:       reason,
				})
			},
		},
	)

	if err != nil {
		if !entry.isStopped() {
			kind, reason := extractErrorKind(err)
			entry.emit(contract.Event{
				Version:      contract.ContractVersion,
				Lease:        entry.lease,
				Generation:   entry.generation,
				NetworkEpoch: entry.epoch,
				Kind:         contract.EventFailed,
				Phase:        contract.PhaseFailed,
				ErrorKind:    kind,
				LastPhase:    entry.currentPhase(),
				Reason:       reason,
			})
		}
		m.deleteLease(entry.lease)
		entry.leaseCancel()
		return
	}

	entry.mu.Lock()
	alreadyStopped := entry.stopped
	if !alreadyStopped {
		entry.prov = prov
	}
	entry.mu.Unlock()

	if alreadyStopped && prov != nil {
		_ = prov.Stop()
	}
}

// Stop deterministically cancels and stops the lease. All concurrent callers wait until shutdown completes. Idempotent.
func (m *Manager) Stop(leaseID int64) error {
	m.mu.Lock()
	entry := m.leases[leaseID]
	m.mu.Unlock()
	if entry == nil {
		return nil
	}

	entry.stopOnce.Do(func() {
		defer close(entry.stopDone)

		entry.mu.Lock()
		entry.stopped = true
		prov := entry.prov
		entry.mu.Unlock()

		entry.leaseCancel()

		var stopErr error
		if prov != nil {
			stopErr = prov.Stop()
		}

		<-entry.done

		// Re-check prov in case runLease stored it right before Stop acquired entry.mu.
		entry.mu.Lock()
		lateProv := entry.prov
		if lateProv == prov {
			lateProv = nil
		}
		entry.mu.Unlock()
		if lateProv != nil {
			if err := lateProv.Stop(); err != nil && stopErr == nil {
				stopErr = err
			}
		}

		entry.stopErr = stopErr
		m.deleteLease(leaseID)
	})

	<-entry.stopDone
	return entry.stopErr
}

// StopAll deterministically stops every active lease.
func (m *Manager) StopAll() {
	m.mu.Lock()
	ids := make([]int64, 0, len(m.leases))
	for id := range m.leases {
		ids = append(ids, id)
	}
	m.mu.Unlock()

	for _, id := range ids {
		_ = m.Stop(id)
	}
}

// LookupMeta returns the generation and network_epoch of a lease if known.
func (m *Manager) LookupMeta(leaseID int64) (generation, epoch int64, ok bool) {
	m.mu.Lock()
	entry := m.leases[leaseID]
	m.mu.Unlock()
	if entry == nil {
		return 0, 0, false
	}
	return entry.generation, entry.epoch, true
}

func (m *Manager) deleteLease(leaseID int64) {
	m.mu.Lock()
	delete(m.leases, leaseID)
	m.mu.Unlock()
}

func (e *leaseEntry) isStopped() bool {
	e.mu.Lock()
	defer e.mu.Unlock()
	return e.stopped
}

func (e *leaseEntry) currentPhase() string {
	e.mu.Lock()
	defer e.mu.Unlock()
	return e.lastPhase
}

func (e *leaseEntry) emit(ev contract.Event) {
	if e.onEvent == nil {
		return
	}
	e.emitMu.Lock()
	defer e.emitMu.Unlock()
	e.onEvent(ev)
}

func extractErrorKind(err error) (string, string) {
	var te *contract.TypedError
	if errors.As(err, &te) {
		return te.Kind, te.Reason
	}
	switch {
	case errors.Is(err, context.DeadlineExceeded):
		return contract.ErrKindDeadlineExceeded, "prepare deadline exceeded"
	case errors.Is(err, context.Canceled):
		return contract.ErrKindCanceled, "operation canceled"
	case errors.Is(err, netenv.ErrProtectFailed):
		return contract.ErrKindTransportFailed, "socket protection failed"
	default:
		return contract.ErrKindTransportFailed, "transport failed"
	}
}
