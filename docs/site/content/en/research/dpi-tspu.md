+++
title = "DPI and TSPU · diagnosing a failed connection"
description = "Compare Xray failure signatures and distinguish measured behavior from hypotheses about filtering."
weight = 10
+++

## What has been measured

Deep packet inspection (DPI) classifies traffic using observable parts of a connection, such as handshake fields, packet lengths, and timing. TSPU is the Russian censorship infrastructure examined by the 2022 Censored Planet study. The researchers identified centrally coordinated devices deployed inside many networks and close to end users. An earlier study measured throttling of Twitter in Russia. These papers describe their own measurements and dates. They cannot identify the cause of an individual Fracture failure. [TSPU, IMC 2022](https://censoredplanet.org/assets/tspu-imc22.pdf) · [Twitter throttling, IMC 2021](https://censoredplanet.org/assets/throttling-imc-paper.pdf)

Fracture's [REALITY/XHTTP research note](https://github.com/izevg/fracture/blob/main/docs/research/reality-xhttp-dpi.md) checks the implementation against Xray 26.3.27 and compares historical, redacted diagnostic logs. It records which observations came from Xray source or logs and which remain hypotheses.

## Read the failure in order

| What you see | What to check next |
| --- | --- |
| `REALITY: received real certificate` or `tls: illegal parameter` | Authentication failed. Verify the running service version, client UUID, public key, short ID, clocks and TLS target. The REALITY implementation records receipt of the target certificate when the handshake has not been verified. |
| `tls: protocol version not supported` | Check whether the client hello offers the TLS version required by the server. Fracture normalizes nondeterministic fingerprints to a stable default. |
| Reset or timeout after an authenticated handshake | Check server logs and compare the same profile on a second network. A repeatable reset can be consistent with traffic classification. Server-side errors, routes and middleboxes can look similar. |
| Small HTTPS responses work, while a full download stalls | Verify that the full body was read, then compare across networks or transport modes supported by the server. Fracture's carousel uses a 256 KiB probe. The reported 16 KiB threshold in the research note is unverified. |
| One SNI works and another fails | Verify the name against the server allowlist and compare on the same network. The difference can come from the server configuration or name-based filtering. |
| Every profile times out with unchanged configuration | Check the uplink, DNS and remote listener before attributing it to DPI. Run an independent HTTPS request with Proxy and Tunnel separately. |

```mermaid
flowchart TD
    A["Connection failed"] --> B{"REALITY authentication error?"}
    B -->|Yes| C["Verify keys, short ID, target and clock"]
    B -->|No| D{"Independent HTTPS returns data?"}
    D -->|No| E["Compare Direct, DNS and the uplink"]
    D -->|Small responses only| F["Read a full response to test for a stall"]
    D -->|Yes| G["Compare identical profiles across networks"]
```

## What Fracture can change

The connection carousel can test stable uTLS fingerprint variants, TLS ClientHello fragmentation and XHTTP connection reuse. A passing probe only establishes reachability during that test. The pinned Xray supports additional transport settings. Changing XHTTP mode, padding or many FinalMask options requires a compatible server. The carousel does not switch them automatically. ECH requires a compatible TLS endpoint and is outside the current Fracture carousel.

The cited Iranian study reported TCP reassembly defeating fragmentation in its own experiment. The experiment used a different transport and network from Fracture's typical REALITY profile. It does not establish the result for TSPU or for every Fracture connection. [Lantern research corpus](https://corpus.lantern.io/papers/2026-pooribitwise-iran-advanced-dpi/)

## Evidence from the Fracture note

- A stale installed service produced a nondeterministic handshake and REALITY authentication failures. Comparing the running service with the packaged version explained that observed session.
- An unchanged configuration passed, then timed out while the uplink changed, then recovered. The episode lacked authentication-failure or post-handshake reset evidence.
- When reporting a new case, record Fracture and service versions, network type, mode, time, the first error, and separate small and bulk results. Replace subscription URLs, private keys, addresses and tokens before sharing.

[Full research note and source references](https://github.com/izevg/fracture/blob/main/docs/research/reality-xhttp-dpi.md) · [Xray REALITY implementation](https://github.com/XTLS/REALITY) · [XHTTP reference](https://xtls.github.io/en/config/transports/xhttp.html)
