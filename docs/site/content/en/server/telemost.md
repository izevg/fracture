+++
title = "Set up a Telemost relay"
description = "Configure a loopback Xray inbound, issue client credentials and run the creator under systemd."
weight = 10
+++

Fracture v1.1.0 supports Telemost relay fallback in **Proxy** mode on desktop and in the VPN service on Android. The public Xray profile remains available for Direct. The relay joins a Telemost room you control and forwards the client's Xray connection to a private inbound on your VPS.

Start with a working [Xray or 3x-ui server]({{< relref "first-server" >}}) and a per-client HTTPS subscription. After setting up the relay, [publish discovery for the subscription]({{< relref "relay-discovery" >}}).

## 1. Configure the public profile and loopback backend

Keep your existing inbounds and subscriptions. For relay users create a VLESS profile with **REALITY**, **XHTTP** and explicit mode **stream-up**, then test it over Direct. In 3x-ui, add it from **Inbounds** and select its client when copying the subscription URL. Use a free public port for this new profile. Leave the VLESS flow empty and XHTTP `downloadSettings` off.

Add another inbound with the same UUID, XHTTP path, REALITY target, server names, private key and short ID. Set its listen address to `127.0.0.1` and port to `14443`. In a standalone Xray configuration, append the following object to the `inbounds` array. In 3x-ui, use the equivalent inbound fields. Add the **public** endpoint to the subscription. The creator connects to the loopback copy.

```json
{
  "listen": "127.0.0.1",
  "port": 14443,
  "tag": "telemost-backend",
  "protocol": "vless",
  "settings": {
    "decryption": "none",
    "clients": [{ "id": "REPLACE_XHTTP_CLIENT_UUID" }]
  },
  "streamSettings": {
    "network": "xhttp",
    "security": "reality",
    "xhttpSettings": { "path": "/xhttp", "mode": "stream-up" },
    "realitySettings": {
      "target": "REPLACE_TLS_TARGET:443",
      "serverNames": ["REPLACE_TLS_TARGET"],
      "privateKey": "REPLACE_XHTTP_SERVER_PRIVATE_KEY",
      "shortIds": ["REPLACE_XHTTP_SHORT_ID"]
    }
  }
}
```

Validate the Xray configuration before applying it. Make sure `127.0.0.1:14443` listens on the VPS and remains inaccessible from the Internet. The creator connects outbound to the provider, so it needs no dedicated inbound firewall rule.

## 2. Prepare the room and certificates

Create a room in [Yandex Telemost](https://telemost.yandex.ru/). Copy the HTTPS invite into a private file named `room.url`, one line. Keep the organizer present for any guest admission prompt. The creator runs as a guest. Both `telemost.yandex.ru` and `telemost.360.yandex.ru` are supported invitation hosts. [Provider network requirements](https://yandex.ru/support/yandex-360/business/admin/ru/network-settings)

In a private directory, generate one creator certificate and one certificate for the pilot client. The creator authenticates the client against your CA and a public-key allowlist. Fracture pins the creator's public key. Keep the CA private key offline once you have issued the client certificate.

```bash
umask 077
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -days 90 -subj '/CN=Fracture Relay CA' -keyout ca.key -out ca.crt \
  -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,cRLSign'
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -days 30 -subj '/CN=Fracture creator' -keyout creator.key -out creator.crt \
  -addext 'basicConstraints=critical,CA:FALSE' -addext 'extendedKeyUsage=serverAuth'
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -subj '/CN=Fracture pilot client' -keyout client.key -out client.csr
printf '%s\n' 'basicConstraints=critical,CA:FALSE' 'extendedKeyUsage=clientAuth' > client.ext
openssl x509 -req -in client.csr -CA ca.crt -CAkey ca.key -CAcreateserial \
  -days 7 -extfile client.ext -out client.crt
openssl verify -purpose sslclient -CAfile ca.crt client.crt
openssl x509 -in client.crt -pubkey -noout |
  openssl pkey -pubin -outform DER |
  openssl dgst -sha256 -r | cut -d ' ' -f 1 > client.spki
```

Build the Linux creator from the Fracture repository on a build host. Use `arm64` in place of `amd64` for an ARM64 VPS. Copy the binary and verify its SHA-256 again on the VPS.

```bash
./build/relay/build-creator.sh linux amd64
shasum -a 256 target/relay/linux-amd64/fracture-telemost-creator
```

## 3. Install and start the creator

Generate the configuration in the same private directory as `room.url` and the certificates. The creator only needs its key, the public CA certificate, and the client public-key digest. Use `client.crt` and `client.key` on the publisher side in the next guide.

```bash
jq -n --rawfile room room.url --rawfile creator creator.crt \
  --rawfile key creator.key --rawfile ca ca.crt --rawfile pin client.spki '
{
  backend_addr: "127.0.0.1:14443",
  room_uri: ($room | rtrimstr("\n")),
  guest_only: true,
  publish_silent_audio: true,
  creator_cert_pem: $creator,
  creator_key_pem: $key,
  client_ca_pem: $ca,
  allowed_client_spki_sha256: [($pin | rtrimstr("\n"))]
}' > creator.json
```

Copy the creator binary, `creator.json`, the [base unit](https://github.com/izevg/fracture/blob/main/deploy/relay/systemd/fracture-relay%40.service) and the [Telemost drop-in](https://github.com/izevg/fracture/tree/main/deploy/relay/systemd/fracture-relay%40telemost.service.d) to the VPS. From that directory:

```bash
sudo install -D -m 0755 fracture-telemost-creator /usr/local/libexec/fracture/fracture-telemost-creator
sudo install -D -m 0600 creator.json /etc/fracture/relay/telemost/creator.json
sudo install -m 0644 'fracture-relay@.service' /etc/systemd/system/
sudo install -D -m 0644 10-creator.conf \
  /etc/systemd/system/fracture-relay@telemost.service.d/10-creator.conf
sudo systemctl daemon-reload
sudo systemctl start fracture-relay@telemost.service
sudo systemctl is-active fracture-relay@telemost.service
```

Systemd passes `creator.json` through `LoadCredential`. When admission is enabled, admit the creator from the organizer account. An active unit only confirms that the process started. Run the authenticated connection check after publishing discovery.

## 4. Publish discovery and verify boot

1. Follow the [subscription discovery guide]({{< relref "relay-discovery" >}}) to install the publisher, route requests through Nginx and check the binding.
2. In Fracture, import the HTTPS subscription and confirm Direct. On a test device where the original endpoint is unavailable, enable **Bypass blocking** and verify HTTPS and a complete download through the chosen profile. Confirm a legacy Xray client still works directly.
3. Restart both services and repeat the checks. After success, enable startup:

```bash
sudo systemctl enable fracture-relay@telemost.service fracture-relay-publisher.service
sudo systemctl is-enabled fracture-relay@telemost.service fracture-relay-publisher.service
```

Renew the room, certificates and inventory before expiry. Advance the publisher revision on each enrollment change. To roll back, remove the discovery routes, stop the pilot creator, revoke the client's key pin and confirm Direct still works. [Canary and rollback runbooks](https://github.com/izevg/fracture/tree/main/deploy/relay/runbook)
