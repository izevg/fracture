package recovery

import (
	"bytes"
	"context"
	"crypto"
	"crypto/ed25519"
	"crypto/rand"
	"crypto/rsa"
	"crypto/sha256"
	"crypto/x509"
	"testing"
	"time"

	"github.com/pion/rtp"
	"github.com/pion/rtp/codecs"
	"whitelist-bypass/relay/tunnel"
)

func receive(server *Server, data []byte, now time.Time) ([]byte, uint32) {
	var installed uint32
	reply := server.Receive(data, now, func(conversation uint32) bool {
		installed = conversation
		return true
	})
	return reply, installed
}

func provision(t *testing.T, now time.Time) (*Client, *Server) {
	t.Helper()
	clientPub, clientKey, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	_, serverKey, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	clientDER, err := x509.MarshalPKIXPublicKey(clientPub)
	if err != nil {
		t.Fatal(err)
	}
	serverDER, err := x509.MarshalPKIXPublicKey(serverKey.Public())
	if err != nil {
		t.Fatal(err)
	}
	client, err := NewClient(clientKey, sha256.Sum256(serverDER))
	if err != nil {
		t.Fatal(err)
	}
	server, err := NewServer(serverKey)
	if err != nil {
		t.Fatal(err)
	}
	server.RememberPeer(&x509.Certificate{
		PublicKey: clientPub, RawSubjectPublicKeyInfo: clientDER,
		NotBefore: now.Add(-time.Minute), NotAfter: now.Add(time.Minute),
	}, func() bool { return true })
	return client, server
}

func TestAuthenticatedPeerRotatesExactlyOnce(t *testing.T) {
	now := time.Now()
	client, server := provision(t, now)

	challenge, before := receive(server, client.Probe(), now)
	repeatChallenge, repeatedBefore := receive(server, client.Probe(), now)
	proof, beforeAck := client.Receive(challenge)
	ack, newConversation := receive(server, proof, now)
	repeatedAck, repeatedRotation := receive(server, proof, now)
	_, clientConversation := client.Receive(ack)
	_, repeatedClient := client.Receive(repeatedAck)

	if len(challenge) == 0 || !bytes.Equal(challenge, repeatChallenge) || before != 0 ||
		repeatedBefore != 0 || beforeAck != 0 || len(proof) == 0 {
		t.Fatal("probe and challenge must be repeatable without changing an active conversation")
	}
	if newConversation == 0 || clientConversation != newConversation {
		t.Fatal("the authenticated endpoints must switch to the same fresh conversation")
	}
	if !bytes.Equal(ack, repeatedAck) || repeatedRotation != 0 || repeatedClient != 0 {
		t.Fatal("retransmissions must recover a lost ACK without rotating again")
	}
}

func TestModifiedOrExpiredProofDoesNotRotate(t *testing.T) {
	now := time.Now()
	client, server := provision(t, now)
	challenge, _ := receive(server, client.Probe(), now)
	proof, _ := client.Receive(challenge)
	if len(proof) == 0 {
		t.Fatal("expected a proof")
	}
	corrupted := bytes.Clone(proof)
	corrupted[len(corrupted)-1] ^= 1

	corruptedACK, corruptedRotate := receive(server, corrupted, now)
	expiredACK, expiredRotate := receive(server, proof, now.Add(time.Minute))

	if len(corruptedACK) != 0 || corruptedRotate != 0 || len(expiredACK) != 0 || expiredRotate != 0 {
		t.Fatal("modified or expired proof cannot move a conversation")
	}
}

func TestClientRejectsCreatorWithDifferentPin(t *testing.T) {
	now := time.Now()
	client, server := provision(t, now)
	challenge, _ := receive(server, client.Probe(), now)
	proof, _ := client.Receive(challenge)
	ack, _ := receive(server, proof, now)
	if len(ack) == 0 {
		t.Fatal("expected a genuine confirmation")
	}
	client.expectedPeer = sha256.Sum256([]byte("other peer"))

	_, rotated := client.Receive(ack)

	if rotated != 0 {
		t.Fatal("creator signature must be tied to the existing binding pin")
	}
}

func TestClientOnlyAnswersAChallengeSignedByThePinnedCreator(t *testing.T) {
	now := time.Now()
	client, server := provision(t, now)
	legitimate, _ := receive(server, client.Probe(), now)
	parsed, ok := decode(legitimate)
	if !ok {
		t.Fatal("server did not return a decodable challenge")
	}
	forged := encode(challenge, parsed.transcript, nil)

	forgedProof, forgedRotation := client.Receive(forged)
	genuineProof, _ := client.Receive(legitimate)

	if len(forgedProof) != 0 || forgedRotation != 0 || len(genuineProof) == 0 {
		t.Fatal("only a signed challenge from the pinned creator may elicit a proof")
	}
}

func TestCreatorDoesNotConfirmAnUninstalledConversation(t *testing.T) {
	now := time.Now()
	client, server := provision(t, now)
	challenge, _ := receive(server, client.Probe(), now)
	proof, _ := client.Receive(challenge)

	refused := server.Receive(proof, now, func(uint32) bool { return false })
	accepted, installed := receive(server, proof, now)

	if len(refused) != 0 || len(accepted) == 0 || installed == 0 {
		t.Fatal("confirmation must only follow installation and leave failed installation retryable")
	}
}

func TestRSA4096RecoveryFitsInOneRTPPacket(t *testing.T) {
	now := time.Now()
	client, server := provision(t, now)
	key, err := rsa.GenerateKey(rand.Reader, 4096)
	if err != nil {
		t.Fatal(err)
	}
	custom, err := NewServer(key)
	if err != nil {
		t.Fatal(err)
	}
	custom.RememberPeer(server.peer, func() bool { return true })
	client.expectedPeer = custom.binding.creator
	obf, err := tunnel.NewTunnelObfuscator([]byte("test-recovery-packet-size"))
	if err != nil {
		t.Fatal(err)
	}
	packetizer := rtp.NewPacketizer(1200, 96, 1, &codecs.VP8Payloader{EnablePictureID: true}, rtp.NewFixedSequencer(0), 90000)
	for range 128 {
		packetizer.Packetize([]byte{0}, 3000)
	}

	challenge, _ := receive(custom, client.Probe(), now)
	proof, _ := client.Receive(challenge)
	ack, installed := receive(custom, proof, now)
	_, selected := client.Receive(ack)

	if installed == 0 || installed != selected {
		t.Fatal("RSA-4096 creator did not negotiate an authenticated rotation")
	}
	for _, payload := range [][]byte{challenge, ack} {
		frame := tunnel.EncodeFrame(tunnel.ControlConnID, tunnel.MsgUDPReply, payload)
		vp8 := obf.EncodeData(append([]byte{1}, frame...)) // raw KCP channel
		if len(packetizer.Packetize(vp8, 3000)) != 1 {
			t.Fatalf("RSA-4096 frame of %d bytes does not fit in one RTP packet", len(payload))
		}
	}
}

var _ crypto.Signer = ed25519.PrivateKey(nil)

type preparationCarrier struct {
	send   func([]byte)
	rotate func(uint32) bool
}

func (c preparationCarrier) SetOnRawData(func([]byte)) {}

func (c preparationCarrier) SendData(data []byte)                { c.send(data) }
func (c preparationCarrier) SetOnData(func([]byte))              {}
func (c preparationCarrier) SetOnClose(func())                   {}
func (c preparationCarrier) Reconfigure(int, int)                {}
func (c preparationCarrier) RotateConversation(base uint32) bool { return c.rotate(base) }

func TestPreparationIgnoresAnAckFromBeforeTheRotation(t *testing.T) {
	now := time.Now()
	client, server := provision(t, now)
	ctx, finish := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer finish()
	var prep *Preparation
	var installed, configAfterRotation bool
	carrier := preparationCarrier{
		send: func(frame []byte) {
			tunnel.DecodeFrames(frame, func(_ uint32, kind byte, data []byte) {
				switch kind {
				case tunnel.MsgUDP:
					reply, _ := receive(server, data, now)
					prep.Raw(reply)
				case tunnel.MsgConfig:
					configAfterRotation = installed
				}
			})
		},
		rotate: func(uint32) bool {
			// A reliable callback from the retired window can finish just before rotation.
			prep.Ack()
			installed = true
			return true
		},
	}
	prep = NewPreparation(carrier, client)

	ready := prep.Run(ctx, tunnel.EncodeVP8Config(24, 1, 1))

	if ready || !installed || !configAfterRotation {
		t.Fatal("readiness requires an ACK for configuration sent after installation")
	}
}

func TestPreparationAcceptsLegacyConfigAckWithoutAChallenge(t *testing.T) {
	client, _ := provision(t, time.Now())
	ctx, finish := context.WithTimeout(context.Background(), time.Second)
	defer finish()
	var prep *Preparation
	carrier := preparationCarrier{
		send: func(frame []byte) {
			tunnel.DecodeFrames(frame, func(_ uint32, kind byte, _ []byte) {
				if kind == tunnel.MsgConfig {
					prep.Ack()
				}
			})
		},
		rotate: func(uint32) bool { t.Fatal("legacy creator cannot request a rotation"); return false },
	}
	prep = NewPreparation(carrier, client)

	if !prep.Run(ctx, tunnel.EncodeVP8Config(24, 1, 1)) {
		t.Fatal("legacy creator ACK did not complete preparation")
	}
}
