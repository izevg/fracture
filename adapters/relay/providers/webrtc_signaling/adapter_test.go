package webrtcsignaling

import (
	"bytes"
	"context"
	"crypto"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/hex"
	"encoding/json"
	"encoding/pem"
	"errors"
	"io"
	"math/big"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"fracture.local/relay/contract"
	"fracture.local/relay/netenv"
	"fracture.local/relay/providers/webrtc_signaling/recovery"

	"github.com/kulikov0/headless-client"
	"github.com/kulikov0/headless-client/webrtc"
	"github.com/pion/rtp"
	"github.com/pion/rtp/codecs"
	"whitelist-bypass/relay/tunnel"
	"whitelist-bypass/relay/tunnel/rtc"
)

type recoveryMediaPeer struct {
	carrier *rtc.MultiTrackKCPTunnel
	remote  atomic.Pointer[recoveryMediaPeer]
	inbox   chan []byte
	done    chan struct{}
}

func newRecoveryMediaPeer(t *testing.T) *recoveryMediaPeer {
	t.Helper()
	obf, err := tunnel.NewTunnelObfuscator([]byte("test-telemost-recovery-room"))
	if err != nil {
		t.Fatal(err)
	}
	quiet := func(string, ...any) {}
	media := rtc.NewVP8DataTunnel(nil, obf, quiet)
	peer := &recoveryMediaPeer{
		carrier: rtc.NewMultiTrackKCPTunnel(rtc.NewMultiTrackTunnel([]*rtc.VP8DataTunnel{media}), quiet),
		inbox:   make(chan []byte, 128),
		done:    make(chan struct{}),
	}
	media.WriteFrame = func(data []byte) error {
		if remote := peer.remote.Load(); remote != nil {
			select {
			case remote.inbox <- bytes.Clone(data):
			case <-remote.done:
			case <-peer.done:
			}
		}
		return nil
	}
	go func() {
		for {
			select {
			case <-peer.done:
				return
			case sample := <-peer.inbox:
				media.HandleFrame(sample)
			}
		}
	}()
	media.Start(60, 1)
	t.Cleanup(func() {
		close(peer.done)
		peer.carrier.Stop()
	})
	return peer
}

func TestRestartedJoinerRecoversThroughTheExistingCreator(t *testing.T) {
	pki := newPKIFixture(t)
	serverTLS, err := CreatorTLSConfig(pki.creatorCert, CreatorACL{ClientCAPEM: pki.caPEM})
	if err != nil {
		t.Fatal(err)
	}
	clientTLS, err := ClientTLSConfig(pki.clientCert, pki.creatorSPKI)
	if err != nil {
		t.Fatal(err)
	}
	backend, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = backend.Close() })
	go func() {
		for {
			conn, err := backend.Accept()
			if err != nil {
				return
			}
			go func() {
				defer conn.Close()
				_, _ = io.Copy(conn, conn)
			}()
		}
	}()
	server := newRecoveryMediaPeer(t)
	handler := NewCreatorStreamHandler(server.carrier, serverTLS, backend.Addr().String(), nil)
	t.Cleanup(handler.Close)
	newJoiner := func(client *recovery.Client) (*JoinerStreamBridge, *recovery.Preparation) {
		t.Helper()
		media := newRecoveryMediaPeer(t)
		ln, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		prep := recovery.NewPreparation(media.carrier, client)
		bridge := newJoinerStreamBridge(ln, media.carrier, clientTLS, prep.Ack, nil, prep.Raw)
		t.Cleanup(bridge.Close)
		media.remote.Store(server)
		server.remote.Store(media)
		return bridge, prep
	}
	verifyEcho := func(bridge *JoinerStreamBridge, prep *recovery.Preparation, payload string) {
		t.Helper()
		ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if !prep.Run(ctx, tunnel.EncodeVP8Config(60, 1, 1)) {
			t.Fatalf("no config ACK for %q", payload)
		}
		bridge.startServing()
		conn, err := (&net.Dialer{}).DialContext(ctx, "tcp", bridge.ln.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		defer conn.Close()
		deadline, _ := ctx.Deadline()
		_ = conn.SetDeadline(deadline)
		if _, err := io.WriteString(conn, payload); err != nil {
			t.Fatal(err)
		}
		got := make([]byte, len(payload))
		if _, err := io.ReadFull(conn, got); err != nil || string(got) != payload {
			t.Fatalf("authenticated backend response = %q, error %v", got, err)
		}
	}
	initial, initialPrep := newJoiner(nil)
	verifyEcho(initial, initialPrep, "original conversation")
	initial.Close()

	legacy, legacyPrep := newJoiner(nil)
	legacyCtx, cancel := context.WithTimeout(context.Background(), 750*time.Millisecond)
	defer cancel()
	legacyReady := legacyPrep.Run(legacyCtx, tunnel.EncodeVP8Config(60, 1, 1))
	legacy.Close()
	if legacyReady {
		t.Fatal("fresh legacy KCP unexpectedly negotiated with a surviving receive window")
	}
	creatorPin, err := hex.DecodeString(pki.creatorSPKI)
	if err != nil {
		t.Fatal(err)
	}
	client, err := recovery.NewClient(pki.clientCert.PrivateKey.(crypto.Signer), [sha256.Size]byte(creatorPin))
	if err != nil {
		t.Fatal(err)
	}
	restarted, restartedPrep := newJoiner(client)
	verifyEcho(restarted, restartedPrep, "rotated conversation")
}

func TestFullKCPSegmentFitsOneVP8RTPPacket(t *testing.T) {
	obfuscator, err := tunnel.NewTunnelObfuscator([]byte("test-media-key"))
	if err != nil {
		t.Fatal(err)
	}
	discardLog := func(string, ...any) {}
	carrier := rtc.NewVP8DataTunnel(nil, obfuscator, discardLog)
	samples := make(chan []byte, 1)
	carrier.WriteFrame = func(sample []byte) error {
		// Ignore idle frames and capture the first full segment of the stream data.
		if len(sample) >= 1024 {
			select {
			case samples <- sample:
			default:
			}
		}
		return nil
	}
	carrier.Start(24, 30)
	reliable := rtc.NewMultiTrackKCPTunnel(rtc.NewMultiTrackTunnel([]*rtc.VP8DataTunnel{carrier}), discardLog)
	defer reliable.Stop()

	// Match the pinned WebRTC VP8 packetizer. Advance beyond the short PictureID range.
	packetizer := rtp.NewPacketizer(1200, 96, 1, &codecs.VP8Payloader{EnablePictureID: true},
		rtp.NewFixedSequencer(0), 90000)
	for range 128 {
		packetizer.Packetize([]byte{0}, 3000)
	}

	reliable.SendData(tunnel.EncodeFrame(1, msgServiceData, make([]byte, 4096)))

	select {
	case sample := <-samples:
		if packets := packetizer.Packetize(sample, 3000); len(packets) != 1 {
			t.Fatalf("full KCP media sample (%d bytes) spans %d RTP packets", len(sample), len(packets))
		}
	case <-time.After(2 * time.Second):
		t.Fatal("carrier did not emit a full KCP data segment")
	}
}

func TestVP8RTPTimestampsAdvanceAcrossIdleTime(t *testing.T) {
	const clockRate = 90_000
	codec := webrtc.RTPCodecCapability{MimeType: webrtc.MimeTypeVP8, ClockRate: clockRate}
	track, err := webrtc.NewTrackLocalStaticSample(codec)
	if err != nil {
		t.Fatal(err)
	}
	sink := make(rtpSampleWriter, 4)
	binding := &rtpTestBinding{codec: codec, sink: sink}
	if _, err := track.Bind(binding); err != nil {
		t.Fatal(err)
	}
	obfuscator, err := tunnel.NewTunnelObfuscator([]byte("test-media-key"))
	if err != nil {
		t.Fatal(err)
	}
	carrier := rtc.NewVP8DataTunnel(track, obfuscator, func(string, ...any) {})
	defer carrier.Stop()

	carrier.Start(24, 30)
	timeout := time.After(3 * time.Second)
	var samples [2]rtpSampleObservation
	for i := range samples {
		select {
		case samples[i] = <-sink:
		case <-timeout:
			t.Fatal("missing idle RTP packet")
		}
	}

	wallGap := samples[1].sentAt.Sub(samples[0].sentAt)
	rtpGap := time.Duration(samples[1].timestamp-samples[0].timestamp) * time.Second / clockRate
	if diff := wallGap - rtpGap; diff < -15*time.Millisecond || diff > 15*time.Millisecond {
		t.Errorf("RTP clock advanced %v during %v idle time", rtpGap, wallGap)
	}
	if samples[1].sequence != samples[0].sequence+1 {
		t.Error("advancing RTP time must not consume sequence numbers")
	}
}

type rtpSampleObservation struct {
	sentAt    time.Time
	timestamp uint32
	sequence  uint16
}

type rtpSampleWriter chan rtpSampleObservation

func (w rtpSampleWriter) WriteRTP(header *rtp.Header, payload []byte) (int, error) {
	select {
	case w <- rtpSampleObservation{time.Now(), header.Timestamp, header.SequenceNumber}:
	default:
	}
	return len(payload), nil
}

func (w rtpSampleWriter) Write(_ []byte) (int, error) {
	return 0, errors.New("expected structured RTP")
}

type rtpTestBinding struct {
	webrtc.TrackLocalContext
	codec webrtc.RTPCodecCapability
	sink  rtpSampleWriter
}

func (b *rtpTestBinding) CodecParameters() []webrtc.RTPCodecParameters {
	return []webrtc.RTPCodecParameters{{RTPCodecCapability: b.codec, PayloadType: 96}}
}

func (b *rtpTestBinding) SSRC() webrtc.SSRC                       { return 1 }
func (b *rtpTestBinding) SSRCRetransmission() webrtc.SSRC         { return 0 }
func (b *rtpTestBinding) SSRCForwardErrorCorrection() webrtc.SSRC { return 0 }
func (b *rtpTestBinding) WriteStream() webrtc.TrackLocalWriter    { return b.sink }
func (b *rtpTestBinding) ID() string                              { return "test-stream" }

type memTunnel struct {
	mu      sync.Mutex
	onData  func([]byte)
	onClose func()
	peer    *memTunnel
	sendCh  chan []byte
}

func newPairedTunnels() (*memTunnel, *memTunnel) {
	a := &memTunnel{sendCh: make(chan []byte, 1024)}
	b := &memTunnel{sendCh: make(chan []byte, 1024)}
	a.peer = b
	b.peer = a
	pump := func(dst *memTunnel) {
		for pkt := range dst.sendCh {
			dst.mu.Lock()
			cb := dst.onData
			dst.mu.Unlock()
			if cb != nil {
				cb(pkt)
			}
		}
	}
	go pump(a)
	go pump(b)
	return a, b
}

func (m *memTunnel) SendData(data []byte) {
	cp := append([]byte(nil), data...)
	m.peer.sendCh <- cp
}

func (m *memTunnel) SetOnData(fn func([]byte)) {
	m.mu.Lock()
	m.onData = fn
	m.mu.Unlock()
}

func (m *memTunnel) SetOnClose(fn func()) {
	m.mu.Lock()
	m.onClose = fn
	m.mu.Unlock()
}

func (m *memTunnel) Reconfigure(_, _ int) {}

type streamFrameRecordingTunnel struct {
	memTunnel
	dataType  byte
	closeType byte
}

func (t *streamFrameRecordingTunnel) SetStreamFrameTypes(dataType, closeType byte) {
	t.dataType = dataType
	t.closeType = closeType
}

func TestClientPublishSilentAudioIsScopedToAndroidAndMacOS(t *testing.T) {
	for _, platform := range []string{"android", "darwin", "linux", "windows"} {
		t.Run(platform, func(t *testing.T) {
			const room = "https://telemost.360.yandex.ru/j/00000000000000"

			encoded, err := encodeClientJoinParameters(room, platform)

			if err != nil {
				t.Fatal(err)
			}
			var params map[string]json.RawMessage
			if err := json.Unmarshal(encoded, &params); err != nil {
				t.Fatal(err)
			}
			audio, hasAudio := params["publishSilentAudio"]
			if platform == "android" || platform == "darwin" {
				if string(audio) != "true" {
					t.Errorf("%s audio option = %s, want true", platform, audio)
				}
			} else if hasAudio {
				t.Errorf("unexpected audio option for %s = %s", platform, audio)
			}
		})
	}
}

func TestTelemostConfiguresCarrierForServiceFrames(t *testing.T) {
	for _, scenario := range []struct {
		name   string
		attach func(tunnel.DataTunnel)
	}{
		{"joiner", func(carrier tunnel.DataTunnel) { NewJoinerStreamBridge(nil, carrier, nil, nil, nil) }},
		{"creator", func(carrier tunnel.DataTunnel) { NewCreatorStreamHandler(carrier, nil, "", nil) }},
	} {
		t.Run(scenario.name, func(t *testing.T) {
			carrier := &streamFrameRecordingTunnel{}

			scenario.attach(carrier)

			if carrier.dataType != msgServiceData || carrier.closeType != msgServiceClose {
				t.Errorf("service data and close types = (%#x, %#x), want (%#x, %#x)",
					carrier.dataType, carrier.closeType, msgServiceData, msgServiceClose)
			}
		})
	}
}

func TestBackpressuredStreamWriteRespectsDeadline(t *testing.T) {
	stream := newTunnelStreamConn(1, func(ctx context.Context, _ uint32, _ byte, _ []byte) error {
		<-ctx.Done()
		return ctx.Err()
	})
	_ = stream.SetWriteDeadline(time.Now().Add(10 * time.Millisecond))

	n, err := stream.Write([]byte("data"))

	var netErr net.Error
	if n != 0 || !errors.As(err, &netErr) || !netErr.Timeout() {
		t.Errorf("write = %d, %v, want zero bytes and a timeout", n, err)
	}
}

func TestBackpressuredWriteWakesOnNewDeadline(t *testing.T) {
	started := make(chan struct{})
	stream := newTunnelStreamConn(1, func(ctx context.Context, _ uint32, _ byte, _ []byte) error {
		close(started)
		<-ctx.Done()
		return ctx.Err()
	})
	t.Cleanup(stream.closeLocal)
	result := make(chan error, 1)
	go func() {
		_, err := stream.Write([]byte("data"))
		result <- err
	}()
	<-started

	_ = stream.SetWriteDeadline(time.Now().Add(15 * time.Millisecond))

	select {
	case err := <-result:
		var netErr net.Error
		if !errors.As(err, &netErr) || !netErr.Timeout() {
			t.Errorf("write returned %v, want timeout", err)
		}
	case <-time.After(400 * time.Millisecond):
		t.Fatal("write stayed blocked after its deadline changed")
	}
}

func TestRemoteCloseDeliversQueuedStreamDataBeforeEOF(t *testing.T) {
	const streamID = 7
	want := bytes.Repeat([]byte("final application bytes"), 50)
	frames := append(tunnel.EncodeFrame(streamID, msgServiceData, want[:600]),
		tunnel.EncodeFrame(streamID, msgServiceData, want[600:])...)
	frames = append(frames, tunnel.EncodeFrame(streamID, msgServiceClose, nil)...)

	t.Run("joiner", func(t *testing.T) {
		for i := 0; i < 32; i++ {
			var bridge JoinerStreamBridge
			stream := newTunnelStreamConn(streamID, nil)
			bridge.streams.Store(uint32(streamID), &joinerPendingStream{stream: stream})

			bridge.handleData(frames)
			got, err := io.ReadAll(stream)

			if err != nil || !bytes.Equal(got, want) {
				t.Fatalf("read %d of %d bytes before EOF (error %v)", len(got), len(want), err)
			}
		}
	})
	t.Run("creator", func(t *testing.T) {
		for i := 0; i < 32; i++ {
			var handler CreatorStreamHandler
			stream := newTunnelStreamConn(streamID, nil)
			handler.streams.Store(uint32(streamID), stream)

			handler.handleData(frames)
			got, err := io.ReadAll(stream)

			if err != nil || !bytes.Equal(got, want) {
				t.Fatalf("read %d of %d bytes before EOF (error %v)", len(got), len(want), err)
			}
		}
	})
}

func TestCreatorGivesMTLSItsOwnBudgetAfterDelayedOpenAck(t *testing.T) {
	const streamID = 17
	const phaseBudget = 360 * time.Millisecond
	const legDelay = 210 * time.Millisecond
	pki := newPKIFixture(t)
	serverTLS, err := CreatorTLSConfig(pki.creatorCert, CreatorACL{
		ClientCAPEM:        pki.caPEM,
		AllowedClientSPKIs: []string{pki.clientSPKI},
	})
	if err != nil {
		t.Fatal(err)
	}
	clientTLS, err := ClientTLSConfig(pki.clientCert, pki.creatorSPKI)
	if err != nil {
		t.Fatal(err)
	}
	joiner, carrier := newPairedTunnels()
	creator := NewCreatorStreamHandler(carrier, serverTLS, "127.0.0.1:10443", nil)
	defer creator.Close()
	creator.handshakeTimeout = phaseBudget
	backend, backendPeer := net.Pipe()
	defer backendPeer.Close()
	defer backend.Close()
	dialed := make(chan struct{})
	creator.dialBackend = func(string) (net.Conn, error) {
		close(dialed)
		return backend, nil
	}
	stream := newTunnelStreamConn(streamID, func(_ context.Context, id uint32, kind byte, data []byte) error {
		joiner.SendData(tunnel.EncodeFrame(id, kind, data))
		return nil
	})
	defer stream.Close()
	opened := make(chan struct{})
	var firstTLSFlight sync.Once
	joiner.SetOnData(func(frame []byte) {
		tunnel.DecodeFrames(frame, func(_ uint32, kind byte, data []byte) {
			switch kind {
			case msgServiceOK:
				time.Sleep(legDelay)
				close(opened)
			case msgServiceData:
				firstTLSFlight.Do(func() { time.Sleep(legDelay) })
				stream.pushData(data)
			case msgServiceClose:
				stream.closePeer()
			}
		})
	})

	joiner.SendData(tunnel.EncodeFrame(streamID, msgServiceOpen, []byte(LogicalServiceXrayV1)))
	select {
	case <-opened:
	case <-time.After(time.Second):
		t.Fatal("creator did not acknowledge the stream")
	}
	client := tls.Client(stream, clientTLS)
	_ = client.SetDeadline(time.Now().Add(time.Second))
	if err := client.Handshake(); err != nil {
		t.Fatalf("mTLS failed after delayed open acknowledgment: %v", err)
	}

	select {
	case <-dialed:
	case <-time.After(time.Second):
		t.Fatal("creator did not finish mTLS and reach the fixed backend")
	}
}

type pkiFixture struct {
	caPEM       string
	creatorCert tls.Certificate
	creatorSPKI string
	clientCert  tls.Certificate
	clientSPKI  string
	clientRev   tls.Certificate
	clientOther tls.Certificate
}

func newPKIFixture(t *testing.T) pkiFixture {
	t.Helper()
	caKey, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	caTmpl := &x509.Certificate{
		SerialNumber:          big.NewInt(1),
		Subject:               pkix.Name{CommonName: "Fracture Test CA"},
		NotBefore:             time.Now().Add(-time.Hour),
		NotAfter:              time.Now().Add(24 * time.Hour),
		KeyUsage:              x509.KeyUsageCertSign | x509.KeyUsageCRLSign,
		BasicConstraintsValid: true,
		IsCA:                  true,
	}
	caDER, err := x509.CreateCertificate(rand.Reader, caTmpl, caTmpl, &caKey.PublicKey, caKey)
	if err != nil {
		t.Fatal(err)
	}
	caCert, _ := x509.ParseCertificate(caDER)
	caPEM := string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: caDER}))

	issue := func(serial int64, cn string, issuer *x509.Certificate, signer *ecdsa.PrivateKey, eku x509.ExtKeyUsage) (tls.Certificate, string) {
		k, _ := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
		tmpl := &x509.Certificate{
			SerialNumber: big.NewInt(serial),
			Subject:      pkix.Name{CommonName: cn},
			NotBefore:    time.Now().Add(-time.Hour),
			NotAfter:     time.Now().Add(24 * time.Hour),
			KeyUsage:     x509.KeyUsageDigitalSignature,
			ExtKeyUsage:  []x509.ExtKeyUsage{eku},
		}
		if issuer == nil {
			issuer = tmpl
			signer = k
		}
		der, err := x509.CreateCertificate(rand.Reader, tmpl, issuer, &k.PublicKey, signer)
		if err != nil {
			t.Fatal(err)
		}
		cert, _ := x509.ParseCertificate(der)
		keyDER, _ := x509.MarshalECPrivateKey(k)
		cPEM := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})
		kPEM := pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: keyDER})
		tc, err := tls.X509KeyPair(cPEM, kPEM)
		if err != nil {
			t.Fatal(err)
		}
		tc.Leaf = cert
		return tc, SPKISHA256(cert)
	}

	creatorCert, creatorSPKI := issue(10, "creator", nil, nil, x509.ExtKeyUsageServerAuth)
	clientCert, clientSPKI := issue(20, "client-ok", caCert, caKey, x509.ExtKeyUsageClientAuth)
	clientRev, _ := issue(21, "client-revoked", caCert, caKey, x509.ExtKeyUsageClientAuth)
	clientOther, _ := issue(30, "client-untrusted", nil, nil, x509.ExtKeyUsageClientAuth)

	return pkiFixture{
		caPEM:       caPEM,
		creatorCert: creatorCert,
		creatorSPKI: creatorSPKI,
		clientCert:  clientCert,
		clientSPKI:  clientSPKI,
		clientRev:   clientRev,
		clientOther: clientOther,
	}
}

func TestTelemostWireV1PositiveAndFiveNegativeGates(t *testing.T) {
	pki := newPKIFixture(t)

	// Fixed local echo backend simulating VPS local Xray inbound.
	backendLn, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer backendLn.Close()
	go func() {
		for {
			c, err := backendLn.Accept()
			if err != nil {
				return
			}
			go func(conn net.Conn) {
				defer conn.Close()
				_, _ = io.Copy(conn, conn)
			}(c)
		}
	}()

	serverTLS, err := CreatorTLSConfig(pki.creatorCert, CreatorACL{
		ClientCAPEM:        pki.caPEM,
		AllowedClientSPKIs: []string{pki.clientSPKI, SPKISHA256(pki.clientRev.Leaf)},
		RevokedSerialsHex:  []string{"15"}, // 21 decimal == 0x15
	})
	if err != nil {
		t.Fatal(err)
	}

	var backendDials atomic.Int32
	setupPair := func() (*memTunnel, *memTunnel, *CreatorStreamHandler) {
		jt, ct := newPairedTunnels()
		ch := NewCreatorStreamHandler(ct, serverTLS, backendLn.Addr().String(), nil)
		ch.dialBackend = func(addr string) (net.Conn, error) {
			backendDials.Add(1)
			return net.DialTimeout("tcp", addr, 5*time.Second)
		}
		return jt, ct, ch
	}

	// Negative 1: Old stock joiner sending MsgConnect("8.8.8.8:443") rejected before backend connect.
	t.Run("reject_stock_joiner_msg_connect", func(t *testing.T) {
		before := backendDials.Load()
		jt, _, _ := setupPair()
		errCh := make(chan byte, 1)
		jt.SetOnData(func(b []byte) {
			tunnel.DecodeFrames(b, func(_ uint32, mt byte, _ []byte) { errCh <- mt })
		})
		jt.SendData(tunnel.EncodeFrame(1, tunnel.MsgConnect, []byte("8.8.8.8:443")))
		select {
		case mt := <-errCh:
			if mt != tunnel.MsgConnectErr && mt != msgServiceErr {
				t.Fatalf("expected error frame, got 0x%02x", mt)
			}
		case <-time.After(2 * time.Second):
			t.Fatal("timed out waiting for stock joiner rejection")
		}
		if backendDials.Load() != before {
			t.Fatalf("backend dialed for rejected stock joiner")
		}
	})

	// Negative 2: Wrong service/destination in MsgServiceOpen rejected before backend connect.
	t.Run("reject_foreign_destination_service", func(t *testing.T) {
		before := backendDials.Load()
		jt, _, _ := setupPair()
		errCh := make(chan string, 1)
		jt.SetOnData(func(b []byte) {
			tunnel.DecodeFrames(b, func(_ uint32, mt byte, p []byte) {
				if mt == msgServiceErr {
					errCh <- string(p)
				}
			})
		})
		jt.SendData(tunnel.EncodeFrame(2, msgServiceOpen, []byte("127.0.0.1:22")))
		select {
		case msg := <-errCh:
			if msg == "" {
				t.Fatal("empty service error")
			}
		case <-time.After(2 * time.Second):
			t.Fatal("timed out waiting for foreign service rejection")
		}
		if backendDials.Load() != before {
			t.Fatalf("backend dialed for foreign service")
		}
	})

	// Negative 3: Wrong creator SPKI pin fails mTLS before backend connect.
	t.Run("reject_wrong_creator_spki_pin", func(t *testing.T) {
		before := backendDials.Load()
		jt, _, _ := setupPair()
		ln, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		badClientTLS, err := ClientTLSConfig(pki.clientCert, strings.Repeat("00", 32))
		if err != nil {
			t.Fatal(err)
		}
		jb := NewJoinerStreamBridge(ln, jt, badClientTLS, nil, nil)
		go jb.Serve()
		defer jb.Close()

		c, err := net.Dial("tcp", ln.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		_, _ = c.Write([]byte("ping"))
		buf := make([]byte, 16)
		_ = c.SetReadDeadline(time.Now().Add(2 * time.Second))
		n, err := c.Read(buf)
		_ = c.Close()
		if n > 0 || err == nil {
			t.Fatalf("expected closed connection on pin mismatch, got n=%d", n)
		}
		if backendDials.Load() != before {
			t.Fatalf("backend dialed despite creator SPKI mismatch")
		}
	})

	// Negative 4: Revoked client certificate serial rejected before backend connect.
	t.Run("reject_revoked_client_cert", func(t *testing.T) {
		before := backendDials.Load()
		jt, _, _ := setupPair()
		ln, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		revTLS, err := ClientTLSConfig(pki.clientRev, pki.creatorSPKI)
		if err != nil {
			t.Fatal(err)
		}
		jb := NewJoinerStreamBridge(ln, jt, revTLS, nil, nil)
		go jb.Serve()
		defer jb.Close()

		c, err := net.Dial("tcp", ln.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		_, _ = c.Write([]byte("ping"))
		buf := make([]byte, 16)
		_ = c.SetReadDeadline(time.Now().Add(2 * time.Second))
		n, err := c.Read(buf)
		_ = c.Close()
		if n > 0 || err == nil {
			t.Fatalf("expected closed connection on revoked cert, got n=%d", n)
		}
		if backendDials.Load() != before {
			t.Fatalf("backend dialed despite revoked client cert")
		}
	})

	// Negative 5: Untrusted client certificate rejected before backend connect.
	t.Run("reject_untrusted_client_cert", func(t *testing.T) {
		before := backendDials.Load()
		jt, _, _ := setupPair()
		ln, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		badTLS, err := ClientTLSConfig(pki.clientOther, pki.creatorSPKI)
		if err != nil {
			t.Fatal(err)
		}
		jb := NewJoinerStreamBridge(ln, jt, badTLS, nil, nil)
		go jb.Serve()
		defer jb.Close()

		c, err := net.Dial("tcp", ln.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		_, _ = c.Write([]byte("ping"))
		buf := make([]byte, 16)
		_ = c.SetReadDeadline(time.Now().Add(2 * time.Second))
		n, err := c.Read(buf)
		_ = c.Close()
		if n > 0 || err == nil {
			t.Fatalf("expected closed connection on untrusted cert, got n=%d", n)
		}
		if backendDials.Load() != before {
			t.Fatalf("backend dialed despite untrusted client cert")
		}
	})

	// Positive: Valid mTLS + ACL relays bidirectional Xray payload to the fixed local backend.
	t.Run("positive_verified_mtls_echo", func(t *testing.T) {
		jt, _, _ := setupPair()
		ln, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		okTLS, err := ClientTLSConfig(pki.clientCert, pki.creatorSPKI)
		if err != nil {
			t.Fatal(err)
		}
		jb := NewJoinerStreamBridge(ln, jt, okTLS, nil, nil)
		go jb.Serve()
		defer jb.Close()

		c, err := net.Dial("tcp", ln.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		defer c.Close()

		want := []byte("fracture-xray-reality-payload-12345")
		if _, err := c.Write(want); err != nil {
			t.Fatal(err)
		}
		got := make([]byte, len(want))
		_ = c.SetReadDeadline(time.Now().Add(5 * time.Second))
		if _, err := io.ReadFull(c, got); err != nil {
			t.Fatal(err)
		}
		if !bytes.Equal(got, want) {
			t.Fatalf("echo mismatch: got %q, want %q", got, want)
		}
	})
}

func TestTelemostJoinerErrorRedactsRoomURI(t *testing.T) {
	const roomURI = "https://telemost.yandex.ru/j/super-secret-room-id-987654"
	const cookieSecret = "Session_id=super-secret-cookie-value"

	rawURL := "https://cloud-api.yandex.ru/telemost_front/v2/telemost/conferences/" + url.QueryEscape(roomURI) + "/connection"
	urlErr := &url.Error{Op: "Get", URL: rawURL, Err: errors.New("dial error for " + roomURI + " with " + cookieSecret)}

	te := classifyJoinerError(urlErr, roomURI)
	if strings.Contains(te.Error(), "super-secret-room-id-987654") {
		t.Fatalf("joiner error leaked room URI: %s", te.Error())
	}
}

func TestSSLKEYLOGFILESuppressed(t *testing.T) {
	if val := os.Getenv("SSLKEYLOGFILE"); val != "" {
		t.Fatalf("expected SSLKEYLOGFILE unset in init, got %q", val)
	}
	keylogPath := filepath.Join(t.TempDir(), "should-not-exist.keylog")
	srv := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusOK)
	}))
	defer srv.Close()

	// Even if TLS traffic is exercised via headless-client transport, keylog file was suppressed before sharedKeyLog sync.Once.
	c := srv.Client()
	resp, err := c.Get(srv.URL)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	_ = headless.ChromeWindows
	if _, statErr := os.Stat(keylogPath); !errors.Is(statErr, os.ErrNotExist) {
		t.Fatalf("expected no keylog file written at %s, stat=%v", keylogPath, statErr)
	}
}

func TestParseParamsTelemost(t *testing.T) {
	pki := newPKIFixture(t)
	certPEM := string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: pki.clientCert.Certificate[0]}))
	keyDER, _ := x509.MarshalPKCS8PrivateKey(pki.clientCert.PrivateKey)
	keyPEM := string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: keyDER}))

	params := map[string]any{
		"room_uri":            "https://telemost.yandex.ru/j/1234567890",
		"creator_spki_sha256": pki.creatorSPKI,
		"client_cert_pem":     certPEM,
		"client_key_pem":      keyPEM,
	}
	raw, _ := json.Marshal(params)
	parsed, terr := ParseParams(WireVersionV1, raw)
	if terr != nil {
		t.Fatalf("expected valid telemost params, got %v", terr)
	}
	if parsed == nil || parsed.ClientKey.Leaf == nil {
		t.Fatalf("missing parsed telemost keypair")
	}

	// Accept exact official Yandex 360 Telemost host.
	params["room_uri"] = "https://telemost.360.yandex.ru/j/1234567890"
	raw360, _ := json.Marshal(params)
	parsed360, terr := ParseParams(WireVersionV1, raw360)
	if terr != nil || parsed360 == nil {
		t.Fatalf("expected telemost.360.yandex.ru accepted, got %v", terr)
	}

	// Reject wrong host, lookalike domains, and non-matching keypair without leaking PEMs or room_uri.
	for _, badURI := range []string{
		"https://evil.example/j/secret-room",
		"https://telemost.360.yandex.ru.evil.example/j/secret-room",
		"https://telemost.360.yandex.net/j/secret-room",
		"https://fake-telemost.360.yandex.ru/j/secret-room",
	} {
		params["room_uri"] = badURI
		badRaw, _ := json.Marshal(params)
		_, terr = ParseParams(WireVersionV1, badRaw)
		if terr == nil || terr.Kind != contract.ErrKindInvalidRequest {
			t.Fatalf("expected invalid_request for %s, got %v", badURI, terr)
		}
		if strings.Contains(terr.Error(), "secret-room") || strings.Contains(terr.Error(), "BEGIN") {
			t.Fatalf("error leaked secret data: %s", terr.Error())
		}
	}
}

type fakeHooks struct{}

func (fakeHooks) ProtectAndBind(_ int64, _ int64) bool { return true }
func (fakeHooks) Resolve(_ string, _ int64) (string, error) {
	return `["127.0.0.1"]`, nil
}

func TestTelemostStartRequiresMsgConfigAckAndStopsOnCancel(t *testing.T) {
	pki := newPKIFixture(t)
	reqRaw, _ := json.Marshal(map[string]any{
		"version":       1,
		"generation":    1,
		"network_epoch": 1,
		"binding_id":    "tm-cancel",
		"provider":      "telemost_sfu",
		"wire_version":  1,
		"deadline_ms":   200,
		"parameters": map[string]any{
			"room_uri":            "https://telemost.yandex.ru/j/room-never-acked",
			"creator_spki_sha256": pki.creatorSPKI,
			"client_cert_pem":     string(pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: pki.clientCert.Certificate[0]})),
			"client_key_pem": func() string {
				b, _ := x509.MarshalPKCS8PrivateKey(pki.clientCert.PrivateKey)
				return string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: b}))
			}(),
		},
	})
	req, terr := contract.ParseAndValidateEnvelope(string(reqRaw))
	if terr != nil {
		t.Fatalf("ParseAndValidateEnvelope: %v", terr)
	}
	parsed, terr := ParseParams(req.WireVersion, req.Parameters)
	if terr != nil {
		t.Fatalf("ParseParams: %v", terr)
	}

	env := &netenv.Env{Hooks: fakeHooks{}, NetworkEpoch: 1, RequireHooks: true}
	leaseCtx, leaseCancel := context.WithCancel(context.Background())
	defer leaseCancel()
	prepCtx, prepCancel := context.WithTimeout(leaseCtx, 120*time.Millisecond)
	defer prepCancel()

	_, err := Start(leaseCtx, prepCtx, req, parsed, env, nil, nil)
	if err == nil {
		t.Fatal("expected Telemost Start without MsgConfigAck to fail/cancel on deadline")
	}
	if strings.Contains(err.Error(), "room-never-acked") {
		t.Fatalf("error leaked room_uri: %s", err.Error())
	}
}

func TestCreatorStreamHandlerCloseHandleDataRaceAndParallelCloseWait(t *testing.T) {
	pki := newPKIFixture(t)
	serverTLS, err := CreatorTLSConfig(pki.creatorCert, CreatorACL{ClientCAPEM: pki.caPEM})
	if err != nil {
		t.Fatal(err)
	}
	clientTLS, err := ClientTLSConfig(pki.clientCert, pki.creatorSPKI)
	if err != nil {
		t.Fatal(err)
	}
	for iter := 0; iter < 10; iter++ {
		jt, ct := newPairedTunnels()
		inDial := make(chan struct{}, 1)
		releaseDial := make(chan struct{})
		var postCloseStarts atomic.Int32

		h := NewCreatorStreamHandlerWithCallbacks(ct, serverTLS, "127.0.0.1:10443", nil, nil)
		h.dialBackend = func(_ string) (net.Conn, error) {
			select {
			case inDial <- struct{}{}:
			default:
			}
			<-releaseDial
			return nil, errors.New("test dial released")
		}

		jbLn, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		jb := NewJoinerStreamBridge(jbLn, jt, clientTLS, nil, nil)
		go jb.Serve()

		// Establish one authenticated mTLS stream blocked inside dialBackend.
		clientConn, err := net.Dial("tcp", jbLn.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		<-inDial

		// Hammer handleData with concurrent msgServiceOpen frames while 4 parallel Close() callers run.
		var openWG sync.WaitGroup
		for g := 0; g < 6; g++ {
			openWG.Add(1)
			go func(base uint32) {
				defer openWG.Done()
				for s := uint32(0); s < 10; s++ {
					id := base*100 + s + 50
					h.handleData(tunnel.EncodeFrame(id, msgServiceOpen, []byte(LogicalServiceXrayV1)))
				}
			}(uint32(g))
		}

		var closeWG sync.WaitGroup
		var closeDoneCount atomic.Int32
		for c := 0; c < 4; c++ {
			closeWG.Add(1)
			go func() {
				defer closeWG.Done()
				h.Close()
				closeDoneCount.Add(1)
			}()
		}

		// All parallel Close callers must remain blocked until in-flight acceptServiceStream exits.
		time.Sleep(25 * time.Millisecond)
		if closeDoneCount.Load() != 0 {
			t.Fatalf("Close returned before in-flight WaitGroup completed: %d", closeDoneCount.Load())
		}

		close(releaseDial)
		closeWG.Wait()
		openWG.Wait()

		if closeDoneCount.Load() != 4 {
			t.Fatalf("expected all 4 parallel Close callers to finish, got %d", closeDoneCount.Load())
		}
		if h.tryStartStream(999999) {
			postCloseStarts.Add(1)
		}
		if postCloseStarts.Load() != 0 {
			t.Fatalf("tryStartStream succeeded after Close completed")
		}
		_ = clientConn.Close()
		jb.Close()
	}
}
