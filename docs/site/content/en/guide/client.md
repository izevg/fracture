+++
title = "Connection setup"
description = "Import a subscription, verify Direct, and opt in to a relay when needed."
weight = 20
+++

## Import a profile

1. Open **Subscriptions** and paste the HTTPS subscription URL from your operator. A VLESS link or inline subscription also works for a direct connection.
2. Preview, save the subscription, then select a supported profile.
3. Open **Connection**, select **Proxy** or **Tunnel** on desktop, and connect. Android uses its built-in VPN service.

| Mode | Traffic |
| --- | --- |
| Proxy | Applications that honor OS proxy settings or explicitly use the local HTTP/SOCKS listener |
| Tunnel | System traffic routed through a virtual interface, with explicit routing exclusions |
| Android VPN | Traffic captured by Android's VPN service |

Test one mode at a time. If Proxy works and Tunnel does not, disconnect Tunnel and check whether another VPN owns the uplink, whether DNS still resolves and whether the installed background service matches the app version. Use **Open logs** in the setup wizard for service errors.

## Enable a Telemost relay

On desktop, switch to **Proxy** for relay fallback in v1.1.0. Android uses the relay in VPN mode.

Use the operator's HTTPS subscription URL to let Fracture discover supported relay bindings. Enable **Bypass blocking** in the connection settings, or accept **Try bypassing blocking** when Direct fails and Fracture offers a relay. The main Connect switch still controls the session. If the operator has no matching active binding or the subscription origin is unreachable on a fresh device, use a working network to refresh the subscription or ask the operator for access.

The room link and client credentials come from the operator's authorized subscription service. A raw VLESS URI is enough for Direct. See [Telemost server setup]({{< relref "/server/telemost" >}}).

Server operators can follow the [subscription discovery setup]({{< relref "/server/relay-discovery" >}}) to publish a binding.
