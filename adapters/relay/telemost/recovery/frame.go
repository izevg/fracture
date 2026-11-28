// Package recovery authenticates a change of the reliable media conversation.
// The media carrier can retransmit these frames before a new KCP session exists.
package recovery

import (
	"bytes"
	"crypto"
	"crypto/ecdsa"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha256"
	"encoding/binary"

	"whitelist-bypass/relay/tunnel"
)

type kind byte

const (
	probe kind = iota + 1
	challenge
	proof
	confirmation

	headerSize = 5 + 16 + 16
	// 1200 RTP budget, fixed RTP and long VP8 headers, encrypted media
	// header with 24-byte nonce and 16-byte tag, and raw/relay framing.
	maxFrameSize = 1200 - 12 - 4 - tunnel.InterframeHdrLen - 24 - 16 - 1 - 4 - tunnel.WireHeaderLen
)

var magic = [4]byte{'F', 'R', 'K', 1}

type nonce [16]byte

type transcript struct {
	client nonce
	server nonce
}
type peerBinding struct {
	client  [sha256.Size]byte
	creator [sha256.Size]byte
}

type frame struct {
	kind kind
	transcript
	payload []byte
}

func decode(data []byte) (frame, bool) {
	if len(data) < headerSize || len(data) > maxFrameSize || !bytes.Equal(data[:4], magic[:]) {
		return frame{}, false
	}
	f := frame{kind: kind(data[4]), payload: data[headerSize:]}
	copy(f.client[:], data[5:21])
	copy(f.server[:], data[21:headerSize])
	if f.client == (nonce{}) {
		return frame{}, false
	}
	if f.kind == probe {
		return f, f.server == (nonce{}) && len(f.payload) == sha256.Size
	}
	if f.kind < challenge || f.kind > confirmation || f.server == (nonce{}) {
		return frame{}, false
	}
	return f, len(f.payload) != 0
}

func encode(key kind, t transcript, data []byte) []byte {
	if len(data) > maxFrameSize-headerSize {
		return nil
	}
	out := make([]byte, 0, headerSize+len(data))
	out = append(out, magic[:]...)
	out = append(out, byte(key))
	out = append(out, t.client[:]...)
	out = append(out, t.server[:]...)
	return append(out, data...)
}

func (b peerBinding) signedDigest(key kind, t transcript) [sha256.Size]byte {
	domain := make([]byte, 0, 128)
	domain = append(domain, "Fracture Telemost KCP recovery v1:"...)
	domain = append(domain, byte(key))
	domain = append(domain, t.client[:]...)
	domain = append(domain, t.server[:]...)
	domain = append(domain, b.client[:]...)
	domain = append(domain, b.creator[:]...)
	return sha256.Sum256(domain)
}

func (b peerBinding) sign(key kind, t transcript, signer crypto.Signer) ([]byte, error) {
	digest := b.signedDigest(key, t)
	var hash crypto.SignerOpts = crypto.SHA256
	if _, pure := signer.Public().(ed25519.PublicKey); pure {
		hash = crypto.Hash(0)
	}
	return signer.Sign(rand.Reader, digest[:], hash)
}

func (b peerBinding) verify(key kind, t transcript, pub crypto.PublicKey, signature []byte) bool {
	digest := b.signedDigest(key, t)
	switch p := pub.(type) {
	case ed25519.PublicKey:
		return ed25519.Verify(p, digest[:], signature)
	case *ecdsa.PublicKey:
		return ecdsa.VerifyASN1(p, digest[:], signature)
	case *rsa.PublicKey:
		return rsa.VerifyPKCS1v15(p, crypto.SHA256, digest[:], signature) == nil
	default:
		return false
	}
}

func (b peerBinding) conversation(t transcript) uint32 {
	digest := b.signedDigest(0, t)
	// The original conversation is below bit 31. Leave eight bits for track indices.
	return binary.BigEndian.Uint32(digest[:4])&0xffffff00 | 0x80000000
}
