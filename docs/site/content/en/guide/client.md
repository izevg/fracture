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

## Enable signaling relays

On desktop, select **Proxy** to use relay fallback in v1.1.0. Android uses relays in VPN mode.

Import your operator's HTTPS subscription. The **ICE Signaling Channel** requires valid signaling credentials. The **WebRTC Signaling Channel** uses a binding provisioned through the subscription.

Enable **Bypass blocking** in the connection settings, or accept **Try bypassing blocking** when Direct fails and Fracture offers a relay. The Connect switch controls the session. Use **Compare paths** to measure latency and download speed on eligible paths without changing the system proxy.

If a fresh device cannot reach the subscription origin, refresh the subscription from a working network. Ask the operator for access if the profile has no matching active binding. [Signaling relays]({{< relref "/server/signaling-relays" >}}) · [Subscription discovery]({{< relref "/server/relay-discovery" >}})
