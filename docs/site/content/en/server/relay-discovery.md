+++
title = "Publish relay discovery on your subscription"
description = "Advertise optional signaling channels alongside an existing HTTPS subscription."
weight = 20
+++

Fracture discovers signaling paths using the existing HTTPS subscription URL. Keep the response body compatible with ordinary Xray clients. When Fracture requests discovery, the subscription server can advertise a short-lived capabilities path on the same origin.

```mermaid
sequenceDiagram
    participant C as Fracture
    participant O as Subscription origin
    C->>O: Request subscription with discovery header
    O-->>C: Original subscription and capabilities path
    C->>O: Request authorized capabilities
    O-->>C: Profile bindings and expiration
```

## Prepare a profile

Start with a working [Xray or 3x-ui server]({{< relref "first-server" >}}). Verify Direct with the subscriber's ordinary profile. For an alternate path, enroll a compatible VLESS/REALITY profile with XHTTP stream-up and confirm that the selected signaling adapter reaches the private Xray inbound. [Signaling relays]({{< relref "signaling-relays" >}})

## Publish capabilities

1. Serve the original subscription over HTTPS. Fracture sends `Fracture-Discovery: 1` with that request.
2. Return `Fracture-Capabilities` with a short-lived origin-relative path for enrolled subscribers. Authorize both requests for the same subscriber and serve discovery responses privately with caching disabled.
3. Publish only active bindings for each eligible profile. Tie the capabilities to the exact subscription response and profile, increase the revision on changes, and set the expiry within the validity of the binding. Preserve Direct when capabilities are absent or expired.

See the [discovery contract](https://github.com/izevg/fracture/blob/main/docs/architecture/wl-bypass/contract/manifest.md) for request validation, matching, and revocation.

## Verify the rollout

1. Fetch the subscription with an ordinary client and confirm Direct still works.
2. Import the same HTTPS URL into Fracture. Confirm the expected signaling channel appears for the selected profile.
3. On an isolated test device where Direct is unavailable, enable relay fallback and verify that an independent HTTPS request succeeds through Fracture.
4. Withdraw the test binding and confirm that Direct still works on a network where the server is reachable.
