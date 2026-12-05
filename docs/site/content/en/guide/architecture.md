+++
title = "How Fracture works"
description = "Explore the desktop and Android runtimes, signaling transports, and update flow."
weight = 30
+++

## Desktop hexagonal architecture

The desktop UI sends typed commands through local IPC, which authenticates the peer before forwarding requests. A single command actor owns connection state and coordinates Xray, network changes, and transport selection. The OS adapter snapshots the settings before applying changes and restores them on disconnect or recovery.

```mermaid
flowchart TD
    UI["Desktop UI shell"] --> IPC["Authenticated IPC boundary"]
    IPC --> Actor["Single-owner command actor"]
    Actor --> OS["OS network adapter: snapshot, apply, restore"]
    Actor --> Xray["Xray core"]
    Actor --> Registry["Pluggable transport registry"]
```

## Mobile and Android TV architecture

The Android UI adapts to phones, tablets, and TVs. Android's VpnService owns the VPN lifecycle and runs Xray locally. On Android TV, a phone can scan a QR code and send a subscription through a temporary HTTP listener on the TV. The transfer requires the same local Wi-Fi network and works without internet access.

```mermaid
flowchart TD
    UI["Adaptive UI: phone, tablet, TV"] --> VPN["VpnService and local runtime"]
    UI --> TV["Android TV pairing screen"]
    TV <-->|"Temporary pairing session"| LAN["Local Wi-Fi HTTP listener"]
    LAN <-->|"Scan QR, send subscription"| Phone["Phone browser"]
```

## Pluggable signaling transports

The core requests a connection through a transport port. The registry resolves the route to Direct, a credential-backed ICE Signaling Channel, or a subscription-provisioned WebRTC Signaling Channel. The alternate paths require user consent. The selected Xray profile still identifies the destination. [Signaling relays]({{< relref "/server/signaling-relays" >}})

```mermaid
flowchart TD
    Port["Core transport port"] --> Registry["Transport registry"]
    Registry --> Direct["Direct adapter"]
    Registry --> ICE["ICE Signaling Channel adapter"]
    Registry --> RTC["WebRTC Signaling Channel adapter"]
```

## Signed in-app updates and distribution

Fracture checks for a newer release. Android store installations open the store, which manages package verification and installation. For direct Android and desktop updates, Fracture verifies the signed release manifest and the matching package before installation.

```mermaid
flowchart TD
    Release["New release available"] --> Channel{"Platform and installation source"}
    Channel -->|"Android store"| Store["App store verifies and installs update"]
    Channel -->|"Android direct or desktop"| Verify{"Signed manifest and package valid?"}
    Verify -->|No| Stop["Reject update"]
    Verify -->|"Yes, Android"| APK["PackageInstaller"]
    Verify -->|"Yes, desktop"| Desktop["Desktop updater"]
```
