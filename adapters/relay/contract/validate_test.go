package contract

import (
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/mlkem"
	"crypto/rand"
	"crypto/sha256"
	"crypto/x509"
	"crypto/x509/pkix"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"encoding/pem"
	"math/big"
	"strings"
	"testing"
	"time"
)

func testMLKEMPubKeyB64(t *testing.T) string {
	t.Helper()
	dk, err := mlkem.GenerateKey768()
	if err != nil {
		t.Fatalf("mlkem keygen: %v", err)
	}
	return base64.StdEncoding.EncodeToString(dk.EncapsulationKey().Bytes())
}

func testSelfSignedKeyPairPEM(t *testing.T, cn string) (certPEM, keyPEM, spkiHex string) {
	t.Helper()
	priv, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatalf("ecdsa keygen: %v", err)
	}
	tmpl := &x509.Certificate{
		SerialNumber: big.NewInt(1),
		Subject:      pkix.Name{CommonName: cn},
		NotBefore:    time.Now().Add(-time.Hour),
		NotAfter:     time.Now().Add(time.Hour),
		KeyUsage:     x509.KeyUsageDigitalSignature,
	}
	der, err := x509.CreateCertificate(rand.Reader, tmpl, tmpl, &priv.PublicKey, priv)
	if err != nil {
		t.Fatalf("create cert: %v", err)
	}
	cert, err := x509.ParseCertificate(der)
	if err != nil {
		t.Fatalf("parse cert: %v", err)
	}
	sum := sha256.Sum256(cert.RawSubjectPublicKeyInfo)
	keyDER, err := x509.MarshalECPrivateKey(priv)
	if err != nil {
		t.Fatalf("marshal key: %v", err)
	}
	cPEM := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: der})
	kPEM := pem.EncodeToMemory(&pem.Block{Type: "EC PRIVATE KEY", Bytes: keyDER})
	return string(cPEM), string(kPEM), hex.EncodeToString(sum[:])
}

func validVKRequestJSON(t *testing.T) string {
	t.Helper()
	req := map[string]any{
		"version":       1,
		"generation":    7,
		"network_epoch": 2,
		"binding_id":    "pilot_vk_1",
		"provider":      "vk_turn",
		"wire_version":  1,
		"deadline_ms":   20000,
		"parameters": map[string]any{
			"turnable_client": map[string]any{
				"type":        "relay",
				"platform_id": "vk.com",
				"user_uuid":   "11111111-1111-4111-8111-111111111111",
				"call_id":     "secret-call-id",
				"gateway":     "203.0.113.10:26000",
				"proto":       "dtls",
				"peers":       1,
				"encryption":  "handshake",
				"pub_key":     testMLKEMPubKeyB64(t),
				"routes": []map[string]any{
					{"route_id": "xray-in", "socket": "tcp", "transport": "mpath"},
				},
			},
		},
	}
	b, _ := json.Marshal(req)
	return string(b)
}

func TestParseAndValidateVKRequestValid(t *testing.T) {
	parsed, terr := ParseAndValidateRequest(validVKRequestJSON(t))
	if terr != nil {
		t.Fatalf("expected valid VK request, got %v", terr)
	}
	if parsed.VK == nil || parsed.VK.TurnableClient.PlatformID != "vk.com" {
		t.Fatalf("unexpected parsed VK state: %+v", parsed)
	}
}

func TestCredentialedVKWireRequiresValidTURNParameters(t *testing.T) {
	var request map[string]any
	if err := json.Unmarshal([]byte(validVKRequestJSON(t)), &request); err != nil {
		t.Fatal(err)
	}
	request["wire_version"] = 2
	parameters := request["parameters"].(map[string]any)
	credential := map[string]any{
		"address": "turn.example.invalid:3478", "username": "test-user", "password": "test-password",
		"expires_at": time.Now().Add(time.Minute).Unix(),
	}
	parameters["turn_credentials"] = credential
	raw, _ := json.Marshal(request)
	if _, failure := ParseAndValidateRequest(string(raw)); failure != nil {
		t.Fatalf("valid credentialed request was refused: %v", failure)
	}

	credential["address"] = "turns://test-password@turn.example.invalid:5349"
	raw, _ = json.Marshal(request)
	if _, failure := ParseAndValidateRequest(string(raw)); failure == nil || strings.Contains(failure.Error(), "test-password") {
		t.Fatal("invalid TURN address must be refused without exposing its content")
	}
	delete(parameters, "turn_credentials")
	raw, _ = json.Marshal(request)
	if _, failure := ParseAndValidateRequest(string(raw)); failure == nil {
		t.Fatal("credentialed wire requires TURN credentials")
	}
}

func TestParseAndValidateVKRejectsUnsafeInputsAndRedactsSecrets(t *testing.T) {
	pub := testMLKEMPubKeyB64(t)
	cases := []struct {
		name   string
		mutate func(m map[string]any)
		kind   string
	}{
		{
			name: "unsupported_provider",
			mutate: func(m map[string]any) {
				m["provider"] = "unknown_provider"
			},
			kind: ErrKindUnsupportedProvider,
		},
		{
			name: "unsupported_wire",
			mutate: func(m map[string]any) {
				m["wire_version"] = 99
			},
			kind: ErrKindUnsupportedWire,
		},
		{
			name: "non_relay_type",
			mutate: func(m map[string]any) {
				p := m["parameters"].(map[string]any)["turnable_client"].(map[string]any)
				p["type"] = "direct"
			},
			kind: ErrKindInvalidRequest,
		},
		{
			name: "subscription_url_in_call_id",
			mutate: func(m map[string]any) {
				p := m["parameters"].(map[string]any)["turnable_client"].(map[string]any)
				p["call_id"] = "https://panel.example/sub/token"
			},
			kind: ErrKindInvalidRequest,
		},
		{
			name: "arbitrary_listen_port",
			mutate: func(m map[string]any) {
				p := m["parameters"].(map[string]any)["turnable_client"].(map[string]any)
				p["ports"] = "1080"
			},
			kind: ErrKindInvalidRequest,
		},
		{
			name: "udp_route_rejected",
			mutate: func(m map[string]any) {
				p := m["parameters"].(map[string]any)["turnable_client"].(map[string]any)
				p["routes"] = []map[string]any{{"route_id": "r1", "socket": "udp", "transport": "mpath"}}
			},
			kind: ErrKindInvalidRequest,
		},
		{
			name: "multiple_routes_rejected",
			mutate: func(m map[string]any) {
				p := m["parameters"].(map[string]any)["turnable_client"].(map[string]any)
				p["routes"] = []map[string]any{
					{"route_id": "r1", "socket": "tcp", "transport": "mpath"},
					{"route_id": "r2", "socket": "tcp", "transport": "mpath"},
				}
			},
			kind: ErrKindInvalidRequest,
		},
		{
			name: "unknown_field_rejected",
			mutate: func(m map[string]any) {
				p := m["parameters"].(map[string]any)["turnable_client"].(map[string]any)
				p["subscription_url"] = "https://bad.example"
			},
			kind: ErrKindInvalidRequest,
		},
		{
			name: "bad_pub_key_rejected",
			mutate: func(m map[string]any) {
				p := m["parameters"].(map[string]any)["turnable_client"].(map[string]any)
				p["pub_key"] = base64.StdEncoding.EncodeToString([]byte("short"))
			},
			kind: ErrKindInvalidRequest,
		},
		{
			name: "none_transport_rejected",
			mutate: func(m map[string]any) {
				p := m["parameters"].(map[string]any)["turnable_client"].(map[string]any)
				p["routes"] = []map[string]any{{"route_id": "r1", "socket": "tcp", "transport": "none"}}
			},
			kind: ErrKindInvalidRequest,
		},
		{
			name: "turn_fixture_in_manifest_rejected",
			mutate: func(m map[string]any) {
				m["parameters"].(map[string]any)["turn_fixture"] = map[string]any{
					"address":  "127.0.0.1:3478",
					"username": "u",
					"password": "super-secret-turn-password",
				}
			},
			kind: ErrKindInvalidRequest,
		},
		{
			name: "resolver_addrs_hostname_rejected",
			mutate: func(m map[string]any) {
				m["resolver_addrs"] = []string{"dns.google:53"}
			},
			kind: ErrKindInvalidRequest,
		},
	}

	_ = pub
	baseRaw := validVKRequestJSON(t)
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			var m map[string]any
			if err := json.Unmarshal([]byte(baseRaw), &m); err != nil {
				t.Fatal(err)
			}
			tc.mutate(m)
			raw, _ := json.Marshal(m)
			_, terr := ParseAndValidateRequest(string(raw))
			if terr == nil {
				t.Fatalf("expected error for %s", tc.name)
			}
			if terr.Kind != tc.kind {
				t.Fatalf("expected kind %s, got %s (%s)", tc.kind, terr.Kind, terr.Reason)
			}
			msg := terr.Error()
			for _, secret := range []string{"super-secret-turn-password", "secret-call-id", "11111111-1111-4111-8111-111111111111", "https://panel.example/sub/token"} {
				if strings.Contains(msg, secret) {
					t.Fatalf("error leaked secret %q: %s", secret, msg)
				}
			}
		})
	}
}

func TestParseAndValidateTelemostRequest(t *testing.T) {
	certPEM, keyPEM, spkiHex := testSelfSignedKeyPairPEM(t, "client-1")
	req := map[string]any{
		"version":       1,
		"generation":    1,
		"network_epoch": 1,
		"binding_id":    "tm-1",
		"provider":      "telemost_sfu",
		"wire_version":  1,
		"deadline_ms":   20000,
		"parameters": map[string]any{
			"room_uri":            "https://telemost.yandex.ru/j/1234567890",
			"creator_spki_sha256": spkiHex,
			"client_cert_pem":     certPEM,
			"client_key_pem":      keyPEM,
		},
	}
	raw, _ := json.Marshal(req)
	parsed, terr := ParseAndValidateRequest(string(raw))
	if terr != nil {
		t.Fatalf("expected valid telemost request, got %v", terr)
	}
	if parsed.Telemost == nil || parsed.Telemost.ClientKey.Leaf == nil {
		t.Fatalf("missing parsed telemost keypair")
	}

	// Accept exact official Yandex 360 Telemost host.
	req["parameters"].(map[string]any)["room_uri"] = "https://telemost.360.yandex.ru/j/1234567890"
	raw360, _ := json.Marshal(req)
	parsed360, terr := ParseAndValidateRequest(string(raw360))
	if terr != nil || parsed360.Telemost == nil {
		t.Fatalf("expected telemost.360.yandex.ru accepted, got %v", terr)
	}

	// Reject wrong host, lookalike domains, and non-matching keypair without leaking PEMs or room_uri.
	for _, badURI := range []string{
		"https://evil.example/j/secret-room",
		"https://telemost.360.yandex.ru.evil.example/j/secret-room",
		"https://telemost.360.yandex.net/j/secret-room",
		"https://fake-telemost.360.yandex.ru/j/secret-room",
	} {
		req["parameters"].(map[string]any)["room_uri"] = badURI
		badRaw, _ := json.Marshal(req)
		_, terr = ParseAndValidateRequest(string(badRaw))
		if terr == nil || terr.Kind != ErrKindInvalidRequest {
			t.Fatalf("expected invalid_request for %s, got %v", badURI, terr)
		}
		if strings.Contains(terr.Error(), "secret-room") || strings.Contains(terr.Error(), "BEGIN") {
			t.Fatalf("error leaked secret data: %s", terr.Error())
		}
	}
}

func TestParseAndValidateFixtureV1VKCompat(t *testing.T) {
	// Matches vk_turn v1 schema including optional name/mask/cloak with a canonical ML-KEM-768 pub_key.
	fixtureVK := map[string]any{
		"version":       1,
		"generation":    1,
		"network_epoch": 1,
		"binding_id":    "vk-node-a-01",
		"provider":      "vk_turn",
		"wire_version":  1,
		"deadline_ms":   15000,
		"parameters": map[string]any{
			"turnable_client": map[string]any{
				"type":        "relay",
				"platform_id": "vk.com",
				"user_uuid":   "550e8400-e29b-41d4-a716-446655440000",
				"call_id":     "123456789",
				"name":        "node-a",
				"routes":      []map[string]any{{"route_id": "node-a-reality-10443", "socket": "tcp", "transport": "mpath"}},
				"gateway":     "203.0.113.45:26000",
				"proto":       "dtls",
				"encryption":  "handshake",
				"peers":       5,
				"pub_key":     testMLKEMPubKeyB64(t),
				"cloak":       "none",
				"mask":        "on",
			},
		},
	}
	raw, _ := json.Marshal(fixtureVK)
	parsed, terr := ParseAndValidateRequest(string(raw))
	if terr != nil {
		t.Fatalf("fixture_v1 vk_turn rejected: %v", terr)
	}
	if parsed.VK.TurnableClient.Name != "node-a" || parsed.VK.TurnableClient.Cloak != "none" || parsed.VK.TurnableClient.Mask != "on" {
		t.Fatalf("optional fields dropped: %+v", parsed.VK.TurnableClient)
	}
}
