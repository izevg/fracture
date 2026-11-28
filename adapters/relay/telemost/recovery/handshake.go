package recovery

import (
	"bytes"
	"crypto"
	"crypto/rand"
	"crypto/sha256"
	"crypto/x509"
	"encoding/binary"
	"errors"
	"sync"
	"time"
)

// Client is used by one preparation attempt and is owned by its media handler.
type Client struct {
	signer       crypto.Signer
	ownPin       [sha256.Size]byte
	expectedPeer [sha256.Size]byte
	transcript
	signedProof []byte
	finished    bool
}

func NewClient(signer crypto.Signer, creatorPin [sha256.Size]byte) (*Client, error) {
	if signer == nil {
		return nil, errors.New("missing client signer")
	}
	der, err := x509.MarshalPKIXPublicKey(signer.Public())
	if err != nil {
		return nil, err
	}
	c := &Client{signer: signer, ownPin: sha256.Sum256(der), expectedPeer: creatorPin}
	_, err = rand.Read(c.client[:])
	return c, err
}

func (c *Client) Probe() []byte {
	return encode(probe, transcript{client: c.client}, c.ownPin[:])
}

// Receive returns a proof to send or a verified replacement conversation to apply.
func (c *Client) Receive(data []byte) ([]byte, uint32) {
	f, ok := decode(data)
	if !ok || c.finished || f.client != c.client {
		return nil, 0
	}
	binding := peerBinding{client: c.ownPin, creator: c.expectedPeer}
	switch f.kind {
	case challenge:
		if !binding.verifyCreator(f) {
			return nil, 0
		}
		if c.server == f.server {
			return bytes.Clone(c.signedProof), 0
		}
		signature, err := binding.sign(proof, f.transcript, c.signer)
		if err != nil {
			return nil, 0
		}
		c.signedProof = encode(proof, f.transcript, signature)
		c.server = f.server
		return bytes.Clone(c.signedProof), 0
	case confirmation:
		if len(c.signedProof) == 0 || c.transcript != f.transcript || !binding.verifyCreator(f) {
			return nil, 0
		}
		c.finished = true
		return nil, binding.conversation(f.transcript)
	}
	return nil, 0
}

func (b peerBinding) verifyCreator(f frame) bool {
	if len(f.payload) < 2 {
		return false
	}
	n := int(binary.BigEndian.Uint16(f.payload[:2]))
	if n == 0 || n >= len(f.payload)-2 {
		return false
	}
	der := f.payload[2 : 2+n]
	if sha256.Sum256(der) != b.creator {
		return false
	}
	pub, err := x509.ParsePKIXPublicKey(der)
	return err == nil && b.verify(f.kind, f.transcript, pub, f.payload[2+n:])
}

const challengeLifetime = 15 * time.Second

// Server remembers the leaf of the last mutually authenticated media peer.
// A challenge alone only creates a pending exchange and never changes the active stream.
type Server struct {
	mu        sync.Mutex
	signer    crypto.Signer
	publicDER []byte
	peer      *x509.Certificate
	binding   peerBinding
	pending   serverExchange
	accepted  serverExchange
}

type serverExchange struct {
	transcript
	until time.Time
	reply []byte
}

func NewServer(signer crypto.Signer) (*Server, error) {
	if signer == nil {
		return nil, errors.New("missing creator signer")
	}
	der, err := x509.MarshalPKIXPublicKey(signer.Public())
	if err != nil {
		return nil, err
	}
	return &Server{signer: signer, publicDER: der, binding: peerBinding{creator: sha256.Sum256(der)}}, nil
}

// RememberPeer must be called only after the application's mTLS and ACL checks.
func (s *Server) RememberPeer(cert *x509.Certificate, active func() bool) {
	if cert == nil {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if !active() {
		return
	}
	pin := sha256.Sum256(cert.RawSubjectPublicKeyInfo)
	if pin != s.binding.client {
		s.pending = serverExchange{}
		s.accepted = serverExchange{}
	}
	s.binding.client = pin
	s.peer = cert
}

// Receive confirms only an authenticated conversation that install has made active.
// Duplicate proofs replay the confirmation without reinstalling the conversation.
func (s *Server) Receive(data []byte, now time.Time, install func(uint32) bool) []byte {
	f, ok := decode(data)
	if !ok {
		return nil
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.peer == nil || now.Before(s.peer.NotBefore) || !now.Before(s.peer.NotAfter) {
		return nil
	}
	switch f.kind {
	case probe:
		if !bytes.Equal(f.payload, s.binding.client[:]) {
			return nil
		}
		if f.client != s.pending.client || !now.Before(s.pending.until) {
			t := transcript{client: f.client}
			if _, err := rand.Read(t.server[:]); err != nil {
				return nil
			}
			s.pending = serverExchange{t, now.Add(challengeLifetime), s.signedFrame(challenge, t)}
		}
		return bytes.Clone(s.pending.reply)
	case proof:
		if f.transcript == s.accepted.transcript && now.Before(s.accepted.until) &&
			s.binding.verify(proof, f.transcript, s.peer.PublicKey, f.payload) {
			return bytes.Clone(s.accepted.reply)
		}
		if f.transcript != s.pending.transcript || !now.Before(s.pending.until) ||
			!s.binding.verify(proof, f.transcript, s.peer.PublicKey, f.payload) {
			return nil
		}
		ack := s.signedFrame(confirmation, f.transcript)
		if len(ack) == 0 || !install(s.binding.conversation(f.transcript)) {
			return nil
		}
		s.accepted = serverExchange{f.transcript, s.pending.until, ack}
		return bytes.Clone(ack)
	}
	return nil
}

func (s *Server) signedFrame(k kind, t transcript) []byte {
	signature, err := s.binding.sign(k, t, s.signer)
	if err != nil || len(s.publicDER)+len(signature)+2 > maxFrameSize-headerSize {
		return nil
	}
	body := binary.BigEndian.AppendUint16(nil, uint16(len(s.publicDER)))
	body = append(body, s.publicDER...)
	body = append(body, signature...)
	return encode(k, t, body)
}
