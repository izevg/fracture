package main

import (
	"bufio"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"os"
	"sync"
	"sync/atomic"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"
	"fracture.local/relay/session"
)

func init() {
	_ = os.Unsetenv("SSLKEYLOGFILE")
}

func main() {
	os.Exit(runPipeServer(os.Stdin, os.Stdout, os.Stderr, session.NewManager()))
}

type pipeEndpointGate struct {
	lease      int64
	generation int64
	epoch      int64
	emit       func(contract.Event)

	nextID  atomic.Int64
	mu      sync.Mutex
	pending map[string]chan error
}

func newPipeEndpointGate(lease, generation, epoch int64, emit func(contract.Event)) *pipeEndpointGate {
	return &pipeEndpointGate{
		lease:      lease,
		generation: generation,
		epoch:      epoch,
		emit:       emit,
		pending:    make(map[string]chan error),
	}
}

func (g *pipeEndpointGate) ApproveEndpoint(ctx context.Context, ip net.IP) error {
	id := fmt.Sprintf("ep-%d-%d", g.lease, g.nextID.Add(1))
	ch := make(chan error, 1)
	g.mu.Lock()
	g.pending[id] = ch
	g.mu.Unlock()

	defer func() {
		g.mu.Lock()
		delete(g.pending, id)
		g.mu.Unlock()
	}()

	g.emit(contract.Event{
		Version:      contract.ContractVersion,
		Lease:        g.lease,
		Generation:   g.generation,
		NetworkEpoch: g.epoch,
		Kind:         contract.EventEndpointPending,
		EndpointID:   id,
		EndpointIP:   ip.String(),
	})

	select {
	case err := <-ch:
		return err
	case <-ctx.Done():
		return ctx.Err()
	}
}

func (g *pipeEndpointGate) resolve(id string, err error) bool {
	g.mu.Lock()
	ch, ok := g.pending[id]
	if ok {
		delete(g.pending, id)
	}
	g.mu.Unlock()
	if !ok {
		return false
	}
	ch <- err
	return true
}

func runPipeServer(stdin io.Reader, stdout io.Writer, stderr io.Writer, mgr *session.Manager) int {
	defer mgr.StopAll()

	var writeMu sync.Mutex
	var brokenOnce sync.Once
	brokenCh := make(chan struct{})
	writeLine := func(v any) bool {
		b, err := json.Marshal(v)
		if err != nil {
			return false
		}
		if len(b) > contract.MaxPipeFrameBytes {
			return false
		}
		writeMu.Lock()
		_, err = stdout.Write(append(b, '\n'))
		writeMu.Unlock()
		if err != nil {
			brokenOnce.Do(func() { close(brokenCh) })
			return false
		}
		return true
	}

	logPhase := func(phase string, lease int64) {
		if stderr == nil {
			return
		}
		_, _ = fmt.Fprintf(stderr, "[fracture-relay] phase=%s lease=%d\n", phase, lease)
	}

	var gatesMu sync.Mutex
	gates := make(map[int64]*pipeEndpointGate)
	var activeLease atomic.Int64

	type scanMsg struct {
		line []byte
		err  error
		eof  bool
	}
	scanCh := make(chan scanMsg, 8)
	go func() {
		scanner := bufio.NewScanner(stdin)
		scanner.Buffer(make([]byte, 4096), contract.MaxPipeFrameBytes)
		for scanner.Scan() {
			cp := append([]byte(nil), scanner.Bytes()...)
			select {
			case scanCh <- scanMsg{line: cp}:
			case <-brokenCh:
				return
			}
		}
		if err := scanner.Err(); err != nil {
			select {
			case scanCh <- scanMsg{err: err}:
			case <-brokenCh:
			}
			return
		}
		select {
		case scanCh <- scanMsg{eof: true}:
		case <-brokenCh:
		}
	}()

	for {
		var msg scanMsg
		select {
		case <-brokenCh:
			mgr.StopAll()
			return 1
		case msg = <-scanCh:
		}

		if msg.eof {
			return 0
		}
		if msg.err != nil {
			_ = writeLine(contract.Event{
				Version:   contract.ContractVersion,
				Kind:      contract.EventFailed,
				ErrorKind: contract.ErrKindInvalidRequest,
				Reason:    "pipe read error or frame exceeds 1 MiB limit",
			})
			return 0
		}

		line := msg.line
		if len(line) == 0 {
			continue
		}
		var cmd contract.PipeCommand
		if err := json.Unmarshal(line, &cmd); err != nil {
			if !writeLine(contract.Event{
				Version:   contract.ContractVersion,
				Kind:      contract.EventFailed,
				ErrorKind: contract.ErrKindInvalidRequest,
				Reason:    "malformed pipe command",
			}) {
				return 1
			}
			continue
		}

		switch cmd.Op {
		case "hello":
			if !writeLine(contract.HelloResponse{
				Version:      contract.ContractVersion,
				Kind:         contract.EventHello,
				Providers:    []string{contract.ProviderVKTurn, contract.ProviderTelemostSFU},
				Wires:        []int{contract.WireVersion, contract.VKCredentialsWireVersion},
				TunSupported: false,
			}) {
				return 1
			}

		case "prepare":
			var reqMeta contract.Request
			_ = json.Unmarshal(cmd.Request, &reqMeta)

			var gate *pipeEndpointGate
			leaseID, err := mgr.Prepare(
				string(cmd.Request),
				nil,
				&lazyGate{fn: func() netenv.EndpointGate {
					if gate == nil {
						return nil
					}
					return gate
				}},
				false,
				func(lease, gen, epoch int64) {
					activeLease.Store(lease)
					if reqMeta.RequireEndpointApproval {
						g := newPipeEndpointGate(lease, gen, epoch, func(ev contract.Event) {
							if !writeLine(ev) {
								go mgr.StopAll()
							}
						})
						gatesMu.Lock()
						gates[lease] = g
						gatesMu.Unlock()
						gate = g
					}
					if !writeLine(contract.Event{
						Version:      contract.ContractVersion,
						Lease:        lease,
						Generation:   gen,
						NetworkEpoch: epoch,
						Kind:         contract.EventAccepted,
					}) {
						go mgr.StopAll()
					}
				},
				func(ev contract.Event) {
					logPhase(ev.Kind, ev.Lease)
					if !writeLine(ev) {
						go mgr.StopAll()
					}
				},
			)
			if err != nil {
				kind, reason := contract.ErrKindInvalidRequest, err.Error()
				if te, ok := err.(*contract.TypedError); ok {
					kind, reason = te.Kind, te.Reason
				}
				if !writeLine(contract.Event{
					Version:      contract.ContractVersion,
					Generation:   reqMeta.Generation,
					NetworkEpoch: reqMeta.NetworkEpoch,
					Kind:         contract.EventFailed,
					Phase:        contract.PhaseFailed,
					ErrorKind:    kind,
					Reason:       reason,
				}) {
					return 1
				}
				continue
			}
			_ = leaseID

		case "endpoint_allowed":
			gatesMu.Lock()
			for _, g := range gates {
				if g.resolve(cmd.EndpointID, nil) {
					break
				}
			}
			gatesMu.Unlock()

		case "endpoint_denied":
			gatesMu.Lock()
			for _, g := range gates {
				if g.resolve(cmd.EndpointID, fmt.Errorf("endpoint denied")) {
					break
				}
			}
			gatesMu.Unlock()

		case "stop":
			target := cmd.Lease
			if target == 0 {
				target = activeLease.Load()
			}
			gen, epoch, _ := mgr.LookupMeta(target)
			stopErr := mgr.Stop(target)
			gatesMu.Lock()
			delete(gates, target)
			gatesMu.Unlock()
			if stopErr != nil {
				logPhase(contract.PhaseFailed, target)
				if !writeLine(contract.Event{
					Version:      contract.ContractVersion,
					Lease:        target,
					Generation:   gen,
					NetworkEpoch: epoch,
					Kind:         contract.EventFailed,
					Phase:        contract.PhaseFailed,
					LastPhase:    contract.PhaseReady,
					ErrorKind:    contract.ErrKindTransportFailed,
					Reason:       "stop cleanup failed",
				}) {
					return 1
				}
				continue
			}
			logPhase(contract.PhaseStopped, target)
			if !writeLine(contract.Event{
				Version:      contract.ContractVersion,
				Lease:        target,
				Generation:   gen,
				NetworkEpoch: epoch,
				Kind:         contract.EventStopped,
				Phase:        contract.PhaseStopped,
			}) {
				return 1
			}

		default:
			if !writeLine(contract.Event{
				Version:   contract.ContractVersion,
				Kind:      contract.EventFailed,
				ErrorKind: contract.ErrKindInvalidRequest,
				Reason:    "unknown pipe op",
			}) {
				return 1
			}
		}
	}
}

type lazyGate struct {
	fn func() netenv.EndpointGate
}

func (l *lazyGate) ApproveEndpoint(ctx context.Context, ip net.IP) error {
	if g := l.fn(); g != nil {
		return g.ApproveEndpoint(ctx, ip)
	}
	return nil
}
