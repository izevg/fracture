+++
title = "Set up your first Xray server"
description = "Prepare a VPS, deploy Xray-core or 3x-ui, and verify a Direct profile before adding a relay."
weight = 5
+++

## What runs on the server

[Xray-core](https://github.com/XTLS/Xray-core) transports your traffic and listens for VLESS connections on the VPS. [3x-ui](https://github.com/MHSanaei/3x-ui) is an optional web panel that manages Xray-core, its inbounds, clients, and subscriptions. Fracture is the client on your device.

| Approach | Use it when |
| --- | --- |
| [Xray-core](https://xtls.github.io/en/document/install.html) | You want to own the JSON configuration and systemd service. Export a VLESS URI for each client. |
| [3x-ui](https://docs.sanaei.dev/docs/) | You want a web panel and per-client HTTPS subscriptions. The panel manages an Xray-core instance. |

## Prepare the VPS

1. Start with a maintained Linux VPS. Make sure you can sign in by SSH and recover through your provider's console.
2. Pick an available public TCP port for Xray. Open that port in the VPS firewall and the hosting provider's security group. The example uses `443`. Choose another port if an HTTPS server already owns it on the same address.
3. If you use a DNS name for your VPS, point its A or AAAA record to the VPS and check it from the client network. For a managed subscription, prepare a trusted HTTPS endpoint.
4. Synchronize the VPS clock. Keep the admin panel reachable only from an admin network or through SSH. Do not expose its default credentials or management port to the Internet.

## Option A · 3x-ui

1. Install 3x-ui and follow its **First login** guide to secure the panel. [Official setup guide](https://docs.sanaei.dev/docs/)
2. In **Inbounds**, add a VLESS inbound. Set its TCP port, choose **RAW/TCP** transport with **REALITY** security, and generate the server key pair and a short ID. Set the REALITY target and server name according to the upstream examples. [Inbound documentation](https://docs.sanaei.dev/docs/config/inbounds/)
3. Add a client with its own UUID and select `xtls-rprx-vision` for this RAW/TCP profile. Save and copy the share link from the client entry. Alternatively, enable HTTPS subscriptions and copy the client's VLESS-compatible subscription URL. [Subscription settings](https://docs.sanaei.dev/docs/config/subscription/)

## Option B · standalone Xray-core

Install Xray-core using the [official Linux instructions](https://xtls.github.io/en/document/install.html) and verify the chosen release. The official systemd installation reads `/usr/local/etc/xray/config.json`. Generate credentials on the VPS.

```bash
xray uuid
xray x25519
openssl rand -hex 8
```

Use the UUID for the client, the private X25519 key only in the server JSON, and the public key in the VLESS share link. The short ID goes on both sides. Choose a reachable target with TLS 1.3 and HTTP/2 as described in the [REALITY documentation](https://xtls.github.io/en/config/transport.html#realityobject).

```json
{
  "log": { "loglevel": "warning" },
  "inbounds": [{
    "listen": "0.0.0.0",
    "port": 443,
    "protocol": "vless",
    "settings": {
      "decryption": "none",
      "clients": [{ "id": "REPLACE_CLIENT_UUID", "flow": "xtls-rprx-vision" }]
    },
    "streamSettings": {
      "network": "raw",
      "security": "reality",
      "realitySettings": {
        "target": "REPLACE_TLS_TARGET:443",
        "serverNames": ["REPLACE_TLS_TARGET"],
        "privateKey": "REPLACE_SERVER_PRIVATE_KEY",
        "shortIds": ["REPLACE_SHORT_ID"]
      }
    }
  }],
  "outbounds": [{ "protocol": "freedom", "tag": "direct" }]
}
```

Save the config with access restricted to the service account. For the official installer, validate it and start or restart the service.

```bash
sudo xray run -test -config /usr/local/etc/xray/config.json
sudo systemctl enable xray
sudo systemctl restart xray
sudo systemctl status xray --no-pager
```

Replace each placeholder in this example client URI. `YOUR_VPS_HOST` is the server Fracture connects to. The `sni` value is the TLS target configured above.

```text
vless://REPLACE_CLIENT_UUID@YOUR_VPS_HOST:443?type=tcp&security=reality&flow=xtls-rprx-vision&fp=chrome&sni=REPLACE_TLS_TARGET&pbk=REPLACE_PUBLIC_KEY&sid=REPLACE_SHORT_ID#Direct
```

## Verify Direct before adding a signaling channel

Import the share link or subscription into Fracture, select the profile, and connect in **Proxy** mode with the relay switch off. Verify a browser-independent HTTPS request through the configured local listener. The default port is `12334`.

```bash
curl --proxy http://127.0.0.1:12334 --fail \
  https://connectivitycheck.gstatic.com/generate_204
```

If the profile fails, first verify the listener port, UUID, server time, public key, short ID and server name. The server and client have to agree on the transport. An ordinary Xray client should also be able to use this endpoint.

The sample above is a Direct RAW/TCP profile. An alternate path uses a separate eligible VLESS/REALITY profile with **XHTTP stream-up** and a private Xray inbound. See [signaling relays]({{< relref "signaling-relays" >}}). For resets, stalls, and authentication errors, see [DPI and TSPU research]({{< relref "/research/dpi-tspu" >}}).
