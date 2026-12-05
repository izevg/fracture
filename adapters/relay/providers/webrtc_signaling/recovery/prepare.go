package recovery

import (
	"bytes"
	"context"
	"time"

	"whitelist-bypass/relay/tunnel"
)

// Carrier exposes conversation installation on the reliable media transport.
type Carrier interface {
	tunnel.DataTunnel
	RotateConversation(uint32) bool
	SetOnRawData(func([]byte))
}

func IsFrame(payload []byte) bool {
	return bytes.HasPrefix(payload, magic[:])
}

// Preparation negotiates recovery alongside the original reliable config exchange.
// The media callback posts events without waiting on transport rotation.
type Preparation struct {
	carrier tunnel.DataTunnel
	client  *Client
	ack     chan struct{}
	frames  chan []byte
}

func NewPreparation(carrier tunnel.DataTunnel, client *Client) *Preparation {
	if _, ok := carrier.(Carrier); !ok {
		client = nil
	}
	return &Preparation{carrier: carrier, client: client, ack: make(chan struct{}, 1), frames: make(chan []byte, 4)}
}

func (p *Preparation) Ack() {
	select {
	case p.ack <- struct{}{}:
	default:
	}
}

func (p *Preparation) Raw(data []byte) {
	if p.client == nil || len(data) > maxFrameSize || !IsFrame(data) {
		return
	}
	select {
	case p.frames <- bytes.Clone(data):
	default:
	}
}

// Run has a single owner and returns only when ready or canceled. Once a pinned
// creator has issued a valid challenge, only an ACK in the new window counts.
func (p *Preparation) Run(ctx context.Context, config []byte) bool {
	if ctx.Err() != nil {
		return false
	}
	p.carrier.SendData(config)
	configRetry := time.NewTicker(3 * time.Second)
	defer configRetry.Stop()

	var rawRetry <-chan time.Time
	var outbound []byte
	var proving, rotated bool
	if p.client != nil {
		outbound = p.client.Probe()
		p.send(outbound)
		ticker := time.NewTicker(400 * time.Millisecond)
		defer ticker.Stop()
		rawRetry = ticker.C
	}
	for {
		select {
		case <-ctx.Done():
			return false
		case <-p.ack:
			if !proving || rotated {
				return ctx.Err() == nil
			}
		case data := <-p.frames:
			if rotated {
				continue
			}
			proof, base := p.client.Receive(data)
			if len(proof) != 0 {
				proving, outbound = true, proof
				p.send(outbound)
			}
			if base != 0 {
				if !p.carrier.(Carrier).RotateConversation(base) {
					return false
				}
				// Rotation waits for reliable callbacks in the retired window.
				// Drop an ACK they posted before sending the new configuration.
				select {
				case <-p.ack:
				default:
				}
				rotated, rawRetry = true, nil
				p.carrier.SendData(config)
			}
		case <-rawRetry:
			p.send(outbound)
		case <-configRetry.C:
			if !proving || rotated {
				p.carrier.SendData(config)
			}
		}
	}
}

func (p *Preparation) send(payload []byte) {
	p.carrier.SendData(tunnel.EncodeFrame(tunnel.ControlConnID, tunnel.MsgUDP, payload))
}
