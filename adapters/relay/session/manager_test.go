package session

import (
	"context"
	"crypto/mlkem"
	"encoding/base64"
	"encoding/json"
	"errors"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"
	"fracture.local/relay/ports"
	"fracture.local/relay/registry"
)

func sampleVKJSON(t *testing.T, gen int64, deadlineMS int64) string {
	t.Helper()
	dk, _ := mlkem.GenerateKey768()
	pub := base64.StdEncoding.EncodeToString(dk.EncapsulationKey().Bytes())
	raw, _ := json.Marshal(map[string]any{
		"version":       1,
		"generation":    gen,
		"network_epoch": 3,
		"binding_id":    "vk-b1",
		"provider":      "vk_turn",
		"wire_version":  1,
		"deadline_ms":   deadlineMS,
		"parameters": map[string]any{
			"turnable_client": map[string]any{
				"type":        "relay",
				"platform_id": "vk.com",
				"user_uuid":   "11111111-1111-4111-8111-111111111111",
				"call_id":     "call-1",
				"gateway":     "127.0.0.1:26000",
				"proto":       "dtls",
				"peers":       1,
				"encryption":  "handshake",
				"pub_key":     pub,
				"routes":      []map[string]any{{"route_id": "r1", "socket": "tcp", "transport": "mpath"}},
			},
		},
	})
	return string(raw)
}

type fakeProv struct {
	stopCalls atomic.Int32
}

func (f *fakeProv) Stop() error {
	f.stopCalls.Add(1)
	return nil
}

func TestManagerPrepareLifecycleAndIdempotentStop(t *testing.T) {
	prov := &fakeProv{}
	m := NewManagerWithStarter(registry.Default(), func(
		_ context.Context,
		_ context.Context,
		_ *registry.ValidatedCall,
		_ *netenv.Env,
		cb ports.Callbacks,
	) (ports.Session, error) {
		cb.OnReady(43210, []string{"127.0.0.1:26000"})
		return prov, nil
	})

	var mu sync.Mutex
	var events []contract.Event
	done := make(chan struct{})

	lease, err := m.Prepare(
		sampleVKJSON(t, 11, 5000),
		nil,
		nil,
		false,
		nil,
		func(ev contract.Event) {
			mu.Lock()
			events = append(events, ev)
			if ev.Kind == contract.EventReady {
				close(done)
			}
			mu.Unlock()
		},
	)
	if err != nil {
		t.Fatalf("Prepare failed: %v", err)
	}
	if lease <= 0 {
		t.Fatalf("expected positive lease ID, got %d", lease)
	}

	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("timed out waiting for ready event")
	}

	mu.Lock()
	if len(events) < 2 || events[0].Kind != contract.EventPreparing || events[1].Kind != contract.EventReady {
		t.Fatalf("unexpected event sequence: %+v", events)
	}
	if events[1].LoopbackPort != 43210 || events[1].Generation != 11 {
		t.Fatalf("unexpected ready payload: %+v", events[1])
	}
	mu.Unlock()

	if err := m.Stop(lease); err != nil {
		t.Fatalf("first Stop failed: %v", err)
	}
	if err := m.Stop(lease); err != nil {
		t.Fatalf("second Stop failed: %v", err)
	}
	if prov.stopCalls.Load() != 1 {
		t.Fatalf("expected provider Stop called once, got %d", prov.stopCalls.Load())
	}
}

func TestManagerPrepareRejectsInvalidSynchronouslyAndRespectsDeadline(t *testing.T) {
	called := false
	m := NewManagerWithStarter(registry.Default(), func(
		_ context.Context,
		prepCtx context.Context,
		_ *registry.ValidatedCall,
		_ *netenv.Env,
		_ ports.Callbacks,
	) (ports.Session, error) {
		called = true
		<-prepCtx.Done()
		return nil, prepCtx.Err()
	})

	if _, err := m.Prepare("{}", nil, nil, false, nil, nil); err == nil {
		t.Fatal("expected synchronous error for invalid request")
	}
	if called {
		t.Fatal("starter should not be called on invalid request")
	}

	failed := make(chan contract.Event, 1)
	lease, err := m.Prepare(sampleVKJSON(t, 2, 50), nil, nil, false, nil, func(ev contract.Event) {
		if ev.Kind == contract.EventFailed {
			failed <- ev
		}
	})
	if err != nil {
		t.Fatalf("Prepare failed: %v", err)
	}
	if lease <= 0 {
		t.Fatalf("expected positive lease")
	}
	select {
	case ev := <-failed:
		if ev.ErrorKind != contract.ErrKindDeadlineExceeded {
			t.Fatalf("expected deadline_exceeded, got %s", ev.ErrorKind)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("timed out waiting for deadline failure")
	}
}

type blockingStopProv struct {
	release   chan struct{}
	finished  atomic.Bool
	stopCalls atomic.Int32
	stopErr   error
}

func (b *blockingStopProv) Stop() error {
	b.stopCalls.Add(1)
	<-b.release
	b.finished.Store(true)
	return b.stopErr
}

func TestManagerLeaseContextSurvivesPrepDeadlineAndConcurrentStopWaits(t *testing.T) {
	wantErr := errors.New("stop cleanup error")
	prov := &blockingStopProv{release: make(chan struct{}), stopErr: wantErr}

	leaseAliveAfterPrep := make(chan bool, 1)
	ready := make(chan struct{})

	m := NewManagerWithStarter(registry.Default(), func(
		leaseCtx context.Context,
		prepCtx context.Context,
		_ *registry.ValidatedCall,
		_ *netenv.Env,
		cb ports.Callbacks,
	) (ports.Session, error) {
		cb.OnReady(41111, []string{"127.0.0.1:26000"})
		go func() {
			<-prepCtx.Done()
			leaseAliveAfterPrep <- (leaseCtx.Err() == nil)
		}()
		return prov, nil
	})

	lease, err := m.Prepare(sampleVKJSON(t, 3, 40), nil, nil, false, nil, func(ev contract.Event) {
		if ev.Kind == contract.EventReady {
			close(ready)
		}
	})
	if err != nil {
		t.Fatalf("Prepare: %v", err)
	}
	<-ready

	select {
	case alive := <-leaseAliveAfterPrep:
		if !alive {
			t.Fatal("leaseCtx expired alongside prepCtx deadline after Ready")
		}
	case <-time.After(2 * time.Second):
		t.Fatal("timed out waiting for prepCtx deadline")
	}

	// Two concurrent Stop callers must both block until prov.Stop completes and both receive stopErr.
	var wg sync.WaitGroup
	errs := make(chan error, 2)
	for i := 0; i < 2; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			errs <- m.Stop(lease)
		}()
	}

	time.Sleep(50 * time.Millisecond)
	close(prov.release)
	wg.Wait()
	close(errs)

	if !prov.finished.Load() || prov.stopCalls.Load() != 1 {
		t.Fatalf("unexpected stop state: finished=%v calls=%d", prov.finished.Load(), prov.stopCalls.Load())
	}
	for e := range errs {
		if !errors.Is(e, wantErr) {
			t.Fatalf("expected concurrent Stop error %v, got %v", wantErr, e)
		}
	}
}
