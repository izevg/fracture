+++
title = "Telemost relay"
description = "Run the creator on a Linux VPS and advertise it through an authorized subscription."
weight = 10
+++

In Fracture 1.1.0, the desktop fallback is available in **Proxy** mode. Android uses it from the VPN service. The relay requires an operator-authorized Telemost room and an eligible VLESS/REALITY profile using XHTTP `stream-up`.

## 1. Keep Direct available

Keep the active public Xray or 3x-ui inbound and HTTPS subscription unchanged. Add a dedicated **loopback** Xray inbound on the VPS for the relayed stream. The examples use TCP `127.0.0.1:14443`. Configure it to accept the same selected VLESS client and the REALITY/XHTTP parameters from the subscribed profile. Confirm an authenticated direct connection before deployment.

## 2. Prepare the Telemost peer

Create a room you control, record its official HTTPS invitation, and keep the organizer available if guest admission is enabled. Issue a creator certificate and per-client certificates from a private CA. Compute SHA-256 over each certificate's DER SubjectPublicKeyInfo.

```bash
openssl x509 -in creator.crt -pubkey -noout \
  | openssl pkey -pubin -outform DER \
  | openssl dgst -sha256
```

Build and install the creator and its supplied systemd unit. Run the build on a development host, then copy the checked binary and the units to the VPS.

```bash
./build/relay/build-creator.sh linux amd64
shasum -a 256 target/relay/linux-amd64/fracture-telemost-creator
```

Install the binary at `/usr/local/libexec/fracture/fracture-telemost-creator`. Deploy the [base unit](https://github.com/izevg/fracture/blob/main/deploy/relay/systemd/fracture-relay%40.service) and [Telemost drop-in](https://github.com/izevg/fracture/tree/main/deploy/relay/systemd/fracture-relay%40telemost.service.d) under `/etc/systemd/system`. Save `/etc/fracture/relay/telemost/creator.json` with owner `root:root` and mode `0600`. Replace every placeholder with your own inputs. The PEM placeholders stand for complete PEM strings with newlines encoded in JSON.

```json
{
  "backend_addr": "127.0.0.1:14443",
  "room_uri": "https://telemost.yandex.ru/j/REPLACE_ROOM_ID",
  "guest_only": true,
  "publish_silent_audio": true,
  "creator_cert_pem": "REPLACE_WITH_CREATOR_CERT_PEM",
  "creator_key_pem": "REPLACE_WITH_CREATOR_PRIVATE_KEY_PEM",
  "client_ca_pem": "REPLACE_WITH_CLIENT_CA_CERT_PEM",
  "allowed_client_spki_sha256": ["REPLACE_WITH_CLIENT_SPKI_SHA256"]
}
```

The systemd unit passes this JSON using `LoadCredential`. The creator connects outbound to Telemost, verifies the client certificate against its CA and allowlist, and forwards to the single configured Xray backend. Keep the private keys, room link and subscriber binding out of public logs and repositories.

## 3. Publish discovery for one subscriber

Build the publisher on a Linux host with `cargo build --locked --release -p relay-publisher`. The [publisher service](https://github.com/izevg/fracture/blob/main/deploy/relay/systemd/fracture-relay-publisher.service) expects the binary at `/usr/local/libexec/fracture/relay-publisher`, the inventory at `/etc/fracture/relay/publisher/config.json`, and a raw 32-byte ticket key at `/etc/fracture/relay/publisher/ticket-key`. Generate the key with `openssl rand -out ticket-key 32` in a private directory. Store both credential files with mode `0600`.

Use the provided [inventory example](https://github.com/izevg/fracture/blob/main/deploy/relay/publisher/config.example.json). Set `origin_host` to the subscription hostname and set `upstream` to the actual loopback subscription endpoint. The sample defaults are `127.0.0.1:18080` for the upstream and `127.0.0.1:18191` for the publisher.

Add one enrollment under `subscriptions`. Set `subscriber_id`, the full authorized path and optional query in `target`, an increasing `revision`, the UTC Unix `expires_at`, and SHA-256 `subscription_digest` of the exact upstream response bytes. Each `profiles` entry contains `profile_identity`, `outbound_digest`, `node_id` and `transports`. Compute profile digests with the checkout's canonical outbound, profile identity and outbound digest functions. [Digest contract and test vector](https://github.com/izevg/fracture/blob/main/docs/architecture/wl-bypass/contract/manifest.md#тестовый-вектор-для-издателя-и-клиента)

Put the following object in the profile's `transports` array. Replace `0` with the enrollment's expiry. Use the creator's public-key digest and the **client's** certificate and private key in these fields.

```json
{
  "binding_id": "telemost-canary",
  "wire_version": 1,
  "expires_at": 0,
  "provider": "telemost_sfu",
  "parameters": {
    "room_uri": "https://telemost.yandex.ru/j/REPLACE_ROOM_ID",
    "creator_spki_sha256": "REPLACE_WITH_CREATOR_SPKI_SHA256",
    "client_cert_pem": "REPLACE_WITH_CLIENT_CERT_PEM",
    "client_key_pem": "REPLACE_WITH_CLIENT_PRIVATE_KEY_PEM"
  }
}
```

At the same HTTPS origin, forward only the canary subscription requests with `Fracture-Discovery: 1` and the protected capabilities path to the publisher. Keep ordinary subscription requests on the existing upstream. Disable caching and URI logging for these paths. The publisher verifies the subscriber on both requests and returns the original subscription bytes. [Sample Nginx ingress](https://github.com/izevg/fracture/tree/main/deploy/relay/ingress)

## 4. Verify and enable startup

1. Run `systemd-analyze verify fracture-relay@telemost.service fracture-relay-publisher.service`, then `systemctl daemon-reload` and start both units.
2. Check the services and test the pilot subscription on an isolated device. Confirm normal Direct access first. Deny the direct server endpoint on that device, opt in to the relay, and verify HTTPS and a complete download through the original Xray profile. Confirm that an unauthorized client is rejected and that an ordinary Xray client still connects directly.
3. Restart both services and repeat the checks. After success run `systemctl enable fracture-relay@telemost.service fracture-relay-publisher.service`.
4. Rotate the room or certificates before expiry and increase the revision. For emergency rollback revoke the client and stop the creator, then disable discovery for the canary and repeat the legacy Direct check. [Canary and rollback procedure](https://github.com/izevg/fracture/tree/main/deploy/relay/runbook)
