+++
title = "Signaling relays"
description = "Understand how optional signaling channels connect Fracture to an existing Xray server."
weight = 15
+++

Fracture keeps the Xray profile and its connection path separate. The core transport port defines the connection the runtime needs. The registry selects an adapter to open that path, and Xray carries the session to the server identified by the profile.

| Path | What makes it available |
| --- | --- |
| **Direct** | A compatible Xray profile with a reachable server endpoint. |
| **ICE Signaling Channel** | An eligible profile and valid signaling credentials. |
| **WebRTC Signaling Channel** | An eligible profile with an active media signaling binding from the operator's subscription. |

```mermaid
flowchart TD
    Core["Core transport port"] --> Registry["Transport registry"]
    Registry --> Direct["Direct adapter"]
    Registry --> ICE["ICE Signaling Channel adapter"]
    Registry --> RTC["WebRTC Signaling Channel adapter"]
    Direct --> Server["Xray server"]
    ICE --> Server
    RTC --> Server
```

Keep the public Xray endpoint and standard subscription available for Direct. Advertise eligible channels per profile and subscriber through HTTPS discovery. Fracture checks the binding and its expiry, then uses an alternate path with the user's consent. [Subscription discovery]({{< relref "relay-discovery" >}}) · [Client setup]({{< relref "/guide/client" >}})
