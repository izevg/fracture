+++
title = "How Fracture works"
description = "Follow traffic from the app through Xray, with or without a relay."
weight = 30
+++

## Direct connections

The desktop UI talks to a background service over local authenticated IPC. The service owns the Xray process and applies the selected OS network strategy. Android uses the system VPN API to capture traffic. Xray then uses the outbound from the selected profile.

```mermaid
flowchart LR
    Apps["Applications"] --> Mode["Proxy or TUN"]
    Mode --> Xray["Xray client"]
    Xray -->|Direct VLESS or REALITY| Server["Your Xray server"]
    Server --> Sites["Destinations"]
```

The desktop service saves the network settings it changes and restores them when the session ends. In Tunnel mode it keeps an uplink route for the proxy endpoint so Xray can reach it outside the TUN interface.

## Discovery and relay

Fracture adds `Fracture-Discovery: 1` when fetching an HTTPS subscription. An enabled origin returns the familiar subscription and can advertise an authenticated same-origin capabilities URL. Fracture ties the response to the specific profile and its expiry.

```mermaid
sequenceDiagram
    participant A as Fracture
    participant O as Subscription origin
    participant R as Telemost room
    participant C as Relay creator on VPS
    participant X as Loopback Xray inbound
    A->>O: GET subscription with discovery
    O-->>A: Original subscription and capabilities path
    A->>O: GET authorized capabilities
    O-->>A: Profile-bound relay credentials
    A->>R: Join room after relay opt-in
    C->>R: Join as operator-controlled peer
    A->>C: Authenticate the relay over media
    C->>X: Forward only to the configured TCP inbound
```

The VLESS/REALITY session still ends at the operator's Xray backend. The relay transports the stream and authenticates the creator and client. Ordinary Xray clients keep using the same subscription and direct endpoint. [Wire contract](https://github.com/izevg/fracture/blob/main/docs/architecture/wl-bypass/contract/manifest.md)
