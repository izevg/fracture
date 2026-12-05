package main

import (
	"bufio"
	"bytes"
	"context"
	"crypto/mlkem"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"strings"
	"testing"
	"time"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"
	"fracture.local/relay/ports"
	"fracture.local/relay/registry"
	"fracture.local/relay/session"
)

type pipeFakeProv struct {
	stopped chan struct{}
}

func (p *pipeFakeProv) Stop() error {
	select {
	case <-p.stopped:
	default:
		close(p.stopped)
	}
	return nil
}

func TestPipeHelloPrepareEndpointGateAndStop(t *testing.T) {
	dk, _ := mlkem.GenerateKey768()
	pub := base64.StdEncoding.EncodeToString(dk.EncapsulationKey().Bytes())
	reqJSON, _ := json.Marshal(map[string]any{
		"version":                   1,
		"generation":                9,
		"network_epoch":             4,
		"binding_id":                "darwin-vk",
		"provider":                  "vk_turn",
		"wire_version":              1,
		"deadline_ms":               5000,
		"require_endpoint_approval": true,
		"parameters": map[string]any{
			"turnable_client": map[string]any{
				"type":        "relay",
				"platform_id": "vk.com",
				"user_uuid":   "11111111-1111-4111-8111-111111111111",
				"call_id":     "secret-call",
				"gateway":     "198.51.100.2:26000",
				"proto":       "dtls",
				"peers":       1,
				"encryption":  "handshake",
				"pub_key":     pub,
				"routes":      []map[string]any{{"route_id": "r1", "socket": "tcp", "transport": "mpath"}},
			},
		},
	})

	prov := &pipeFakeProv{stopped: make(chan struct{})}
	mgr := session.NewManagerWithStarter(registry.Default(), func(
		_ context.Context,
		prepCtx context.Context,
		_ *registry.ValidatedCall,
		env *netenv.Env,
		cb ports.Callbacks,
	) (ports.Session, error) {
		if err := env.ApproveIP(prepCtx, net.ParseIP("198.51.100.2")); err != nil {
			return nil, err
		}
		cb.OnReady(40001, []string{"198.51.100.2:26000"})
		return prov, nil
	})

	inR, inW := io.Pipe()
	outR, outW := io.Pipe()
	var stderr bytes.Buffer

	exitCh := make(chan int, 1)
	go func() {
		exitCh <- runPipeServer(inR, outW, &stderr, mgr)
		_ = outW.Close()
	}()

	reader := bufio.NewScanner(outR)
	readEvent := func() map[string]any {
		t.Helper()
		if !reader.Scan() {
			t.Fatalf("stdout closed unexpectedly: %v", reader.Err())
		}
		var m map[string]any
		if err := json.Unmarshal(reader.Bytes(), &m); err != nil {
			t.Fatalf("bad stdout json: %v", err)
		}
		return m
	}

	// 1. Hello
	_, _ = io.WriteString(inW, `{"op":"hello"}`+"\n")
	hello := readEvent()
	if hello["kind"] != contract.EventHello {
		t.Fatalf("expected hello, got %+v", hello)
	}
	if tun, ok := hello["tun_supported"].(bool); !ok || tun {
		t.Fatalf("expected tun_supported=false, got %+v", hello)
	}

	// 2. Prepare -> Accepted -> Preparing -> endpoint_pending -> endpoint_allowed -> Ready
	prepLine, _ := json.Marshal(map[string]any{"op": "prepare", "request": json.RawMessage(reqJSON)})
	_, _ = inW.Write(append(prepLine, '\n'))

	acc := readEvent()
	if acc["kind"] != contract.EventAccepted {
		t.Fatalf("expected accepted first, got %+v", acc)
	}
	leaseID := int64(acc["lease"].(float64))

	var readyEv map[string]any
	for {
		ev := readEvent()
		if ev["kind"] == contract.EventEndpointPending {
			epID := ev["endpoint_id"].(string)
			allowLine, _ := json.Marshal(map[string]any{"op": "endpoint_allowed", "endpoint_id": epID})
			_, _ = inW.Write(append(allowLine, '\n'))
			continue
		}
		if ev["kind"] == contract.EventReady {
			readyEv = ev
			break
		}
	}
	if int(readyEv["loopback_port"].(float64)) != 40001 {
		t.Fatalf("unexpected ready port: %+v", readyEv)
	}

	// 3. Stop -> Stopped
	stopLine, _ := json.Marshal(map[string]any{"op": "stop", "lease": leaseID})
	_, _ = inW.Write(append(stopLine, '\n'))
	stopped := readEvent()
	if stopped["kind"] != contract.EventStopped {
		t.Fatalf("expected stopped, got %+v", stopped)
	}

	// 4. EOF terminates server cleanly.
	_ = inW.Close()
	select {
	case code := <-exitCh:
		if code != 0 {
			t.Fatalf("expected exit 0, got %d", code)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("pipe server did not exit on EOF")
	}

	// Verify no secret leaked to stderr.
	if strings.Contains(stderr.String(), "secret-call") || strings.Contains(stderr.String(), "11111111-1111-4111-8111-111111111111") {
		t.Fatalf("stderr leaked secrets: %s", stderr.String())
	}
}

func pipeVKPrepareLine(t *testing.T, requireEndpointApproval bool) []byte {
	t.Helper()
	dk, err := mlkem.GenerateKey768()
	if err != nil {
		t.Fatal(err)
	}
	pub := base64.StdEncoding.EncodeToString(dk.EncapsulationKey().Bytes())
	reqJSON, err := json.Marshal(map[string]any{
		"version":                   1,
		"generation":                2,
		"network_epoch":             1,
		"binding_id":                "desktop-vk",
		"provider":                  "vk_turn",
		"wire_version":              1,
		"deadline_ms":               5000,
		"require_endpoint_approval": requireEndpointApproval,
		"parameters": map[string]any{
			"turnable_client": map[string]any{
				"type":        "relay",
				"platform_id": "vk.com",
				"user_uuid":   "11111111-1111-4111-8111-111111111111",
				"call_id":     "secret-call",
				"gateway":     "198.51.100.2:26000",
				"proto":       "dtls",
				"peers":       1,
				"encryption":  "handshake",
				"pub_key":     pub,
				"routes":      []map[string]any{{"route_id": "r1", "socket": "tcp", "transport": "mpath"}},
			},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	line, err := json.Marshal(contract.PipeCommand{Op: "prepare", Request: reqJSON})
	if err != nil {
		t.Fatal(err)
	}
	return append(line, '\n')
}

func TestPipeVKWithoutBootstrapFailsClosed(t *testing.T) {
	inR, inW := io.Pipe()
	outR, outW := io.Pipe()
	t.Cleanup(func() {
		_ = inW.Close()
		_ = outR.Close()
	})
	var stderr bytes.Buffer
	exit := make(chan int, 1)
	go func() {
		exit <- runPipeServer(inR, outW, &stderr, session.NewManager(registry.Default()))
		_ = outW.Close()
	}()

	lines := make(chan string, 8)
	go func() {
		defer close(lines)
		scanner := bufio.NewScanner(outR)
		for scanner.Scan() {
			lines <- scanner.Text()
		}
	}()
	readEvent := func() contract.Event {
		t.Helper()
		select {
		case line, ok := <-lines:
			if !ok {
				t.Fatal("sidecar exited before the expected event")
			}
			if strings.Contains(line, "secret-call") || strings.Contains(line, "11111111-1111-4111-8111-111111111111") {
				t.Fatal("sidecar event included VK binding credentials")
			}
			var event contract.Event
			if err := json.Unmarshal([]byte(line), &event); err != nil {
				t.Fatal(err)
			}
			return event
		case <-time.After(2 * time.Second):
			t.Fatal("timed out waiting for sidecar event")
			return contract.Event{}
		}
	}

	if _, err := inW.Write(pipeVKPrepareLine(t, true)); err != nil {
		t.Fatal(err)
	}
	accepted := readEvent()
	if accepted.Kind != contract.EventAccepted || accepted.Lease <= 0 {
		t.Fatalf("unexpected accepted event: %+v", accepted)
	}
	preparing := readEvent()
	if preparing.Kind != contract.EventPreparing || preparing.Lease != accepted.Lease {
		t.Fatalf("unexpected preparing event: %+v", preparing)
	}
	failed := readEvent()
	if failed.Kind != contract.EventFailed || failed.ErrorKind != contract.ErrKindBootstrapUnavailable ||
		failed.Lease != accepted.Lease || failed.Generation != 2 || failed.NetworkEpoch != 1 ||
		failed.LoopbackPort != 0 || len(failed.PhysicalEndpoints) != 0 {
		t.Fatalf("unexpected bootstrap failure: %+v", failed)
	}

	if _, err := fmt.Fprintf(inW, "{\"op\":\"stop\",\"lease\":%d}\n", accepted.Lease); err != nil {
		t.Fatal(err)
	}
	stopped := readEvent()
	if stopped.Kind != contract.EventStopped || stopped.Lease != accepted.Lease {
		t.Fatalf("unexpected stop event: %+v", stopped)
	}
	_ = inW.Close()
	select {
	case code := <-exit:
		if code != 0 {
			t.Fatalf("sidecar exited with status %d", code)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("sidecar did not exit on EOF")
	}
	if strings.Contains(stderr.String(), "secret-call") || strings.Contains(stderr.String(), "11111111-1111-4111-8111-111111111111") {
		t.Fatal("sidecar logs included VK binding credentials")
	}
}

func TestPipeBrokenStdoutStopsLeasesAndExits(t *testing.T) {
	prov := &pipeFakeProv{stopped: make(chan struct{})}

	readySent := make(chan struct{})
	mgr := session.NewManagerWithStarter(registry.Default(), func(
		_ context.Context,
		_ context.Context,
		_ *registry.ValidatedCall,
		_ *netenv.Env,
		cb ports.Callbacks,
	) (ports.Session, error) {
		cb.OnReady(40002, []string{"198.51.100.2:26000"})
		close(readySent)
		return prov, nil
	})

	inR, inW := io.Pipe()
	outR, outW := io.Pipe()
	defer inW.Close()

	exitCh := make(chan int, 1)
	go func() {
		exitCh <- runPipeServer(inR, outW, io.Discard, mgr)
		_ = outW.Close()
	}()

	_, _ = inW.Write(pipeVKPrepareLine(t, false))

	// Drain stdout frames until ready (io.Pipe is synchronous/unbuffered), then break stdout.
	scanner := bufio.NewScanner(outR)
	for scanner.Scan() {
		var m map[string]any
		if err := json.Unmarshal(scanner.Bytes(), &m); err == nil && m["kind"] == contract.EventReady {
			break
		}
	}
	<-readySent

	// Simulate broken stdout pipe while stdin remains open.
	_ = outR.Close()
	_, _ = io.WriteString(inW, `{"op":"hello"}`+"\n")

	select {
	case <-prov.stopped:
	case <-time.After(2 * time.Second):
		t.Fatal("active lease was not stopped after broken stdout pipe")
	}
	select {
	case code := <-exitCh:
		if code == 0 {
			t.Fatalf("expected non-zero exit on broken stdout pipe")
		}
	case <-time.After(2 * time.Second):
		t.Fatal("pipe server hung after broken stdout pipe")
	}
}
