# REALITY / XHTTP failure signatures and DPI knobs

Status: research note, docs only. Pinned Xray: v26.3.27 (`build/xray/pins/xray.txt`).
No live probing was done. No host, UUID, key, short id, path or subscription URL appears here.

Marks: **verified** = read in this repo or in `third_party/xray-core`. **unverified** = no primary source read for this note.

## 1. Decision table

Grep the `xray-error.log` of the failing session. Read the first matching row.

| # | Signature (grep this) | Meaning | Fracture knob | In HEAD? |
|---|---|---|---|---|
| i | `REALITY: received real certificate` or `remote error: tls: illegal parameter` | REALITY auth failed. Causes: fp roll without a usable X25519 share, shortId/pbk mismatch, clock skew, wrong server dest. The server proxied the hello to its dest. | Deterministic fp: `random`, `randomized`, `randomizednoalpn` map to `firefox`. Fp alternates in the carousel. | Yes. `crates/proxy-core/src/protocol/vless.rs:233` (default), `:245-250` (`normalized_fingerprint`), `:269` (REALITY use). Carousel fp alternates: `crates/proxy-core/src/xray/connect/plan/mod.rs:109-120`. Link errors (pbk, sid, skew, dest) have no knob: fix the profile or server. |
| ii | Connection reset (`connection reset by peer`, `read: connection reset`) or timeout right after the TLS handshake completes, with no `real certificate` line | DPI handshake classifier (Iran 2026 pattern, see sources). | Carousel candidates c1..c5 (fragment, xmux, fp). Fragment is likely useless here (row notes). | Carousel: yes (`plan/mod.rs:60-120`). Effective counter: none client-side. Needs server change (unverified). |
| iii | Session connects, then data freezes after about 16 KB. Small probes pass, bulk fails. | Volume/flow classifier. | Bulk probe in the carousel (256 KiB read). xmux and XHTTP mode alternates change flow shape. | Bulk probe: yes, `crates/proxy-core/src/consts/net.rs:37,40` and verdict `crates/proxy-core/src/xray/connect/plan/verdict.rs:42`. xmux: `plan/mod.rs:99-104`. Mode alternates: only via tuning presets, `crates/proxy-core/src/xray/tuning.rs:165,170`. Threshold claim is unverified. |
| iv | Reset on the SNI (fails on this serverName, works with another) | SNI blocklist. | ECH, or a different `serverName` (server cooperation). Fragment only if the DPI does not reassemble. | ECH: no knob. Fragment: yes (`plan/apply.rs:123-133`). |
| v | `tls: protocol version not supported` | Client hello capped at TLS 1.2 against a TLS 1.3-only edge (canon.android-dns-tls RC-TLS). Source: a randomized uTLS roll. | Same normalization as row i, now applied to `security=tls` too. | Yes. `vless.rs:219-220` (tls), `:245-250`. Test: `vless.rs:574` (`tls_nondeterministic_fingerprints_map_to_default`). |

Notes per row:

- Row i vs ii. "Real certificate" means the server answered with its dest certificate, so the client is not authenticated. A DPI reset happens after a successful handshake. Do not mix them. Source for the code path: `third_party/xray-core/transport/internet/reality/reality.go:183-184` (log line when `!uConn.Verified`).
- Row i, why a roll breaks. `third_party/xray-core/transport/internet/tls/tls.go:156-178` (`init()`) builds `random` and `randomized` once per process. A bad roll stays bad until the process exits. The Android in-process libXray keeps it across reconnects.
- Row v. xray can cap the TLS version (`transport/internet/tls/config.go:438-446`, `MaxVersion`). The default Fracture config does not set it, so the cap comes from the uTLS hello.
- Row ii and the carousel. Carousel candidates are tested by the same classifier. A pass is by definition "not blocked now".

## 2. Knobs the pinned Xray vendors

Cites are in `third_party/xray-core` at v26.3.27 (tag `v1.260327.0`). Config parsing is in `infra/conf`.

| Knob | Vendored at | Fracture use | Server cooperation? |
|---|---|---|---|
| uTLS fp alternates | `transport/internet/tls/tls.go:195-210` (`PresetFingerprints`: chrome, firefox, safari, ios, android, edge, 360, qq) | Carousel `K_FP`, `plan/mod.rs:21-35`; enum `connect/overlay.rs:6-28` | No. Note: on the operator's server `chrome` failed and `firefox`/`safari` passed (canon.proxy-dead-rc). |
| Fragment via `dialerProxy` | `proxy/freedom` fragment; `infra/conf/freedom.go:76-84` (`tlshello`); `transport/internet/dialer.go:271-273` (dialerProxy handler) | Carousel `K_FRAG`: `plan/apply.rs:123-133` (hidden freedom, packets `tlshello`, length 100-200, interval 10-20) | No |
| xmux | `infra/conf/transport_internet.go:251-258` (`XmuxConfig`) | Carousel `K_XMUX`: `plan/apply.rs:168-188` | No, but the server must accept the reuse pattern (unverified) |
| XHTTP mode | `infra/conf/transport_internet.go:223,280-285` (`auto`, `packet-up`, `stream-up`, `stream-one`) | Link `mode` is passed as-is: `vless.rs:375-384`. Tuning presets stream-up/packet-up: `tuning.rs:165,170`. `stream-one` is not offered. | **Yes.** Mode must match what the server allows. Carousel excludes it (C3). |
| `xPaddingBytes` and related | `infra/conf/transport_internet.go:225-230` | Not used | **Yes.** Excluded (C3). |
| finalmask | `transport/internet/finalmask/` (fragment, header, noise, mkcp, salamander, sudoku, xdns) | Experimental preset only: `tuning.rs:30,48,180` | **Yes** for most masks. Excluded from the carousel (C3). |
| ECH | `infra/conf/transport_internet.go:664,762` (`echConfigList`); `transport/internet/tls/config.proto:80-86` | Not used | **Yes.** Needs an ECH-enabled edge and a config list (security=tls only). Excluded (C3). Not applicable to REALITY (unverified; read `reality` package for any ECH path before claiming). |

Client-only knobs: fp, fragment, xmux, keepalive. Server-cooperation knobs: XHTTP mode, xPaddingBytes, finalmask, ECH.

### Fragmentation and Iranian DPI

Finding: Iranian DPI does full TCP reassembly and defeats TCP fragmentation (tested with 10-30 byte fragments, 10-20 ms delays, on VLESS+WebSocket behind a CDN). Source: Lantern corpus finding `iran-dpi-tcp-reassembly-defeats-fragmentation`. Verified as a *claim in that source*. Not reproduced by us. The test setup differs from Fracture's (100-200 byte fragments, REALITY or TLS, no CDN), so the effect on Fracture's profile is **unverified**. Keep `K_FRAG` in the carousel: it is cheap and can help against DPI that does not reassemble (rows iv, other regions). Do not rely on it for row ii.

## 3. Current evidence (operator log 2026-10-12)

Source: `docs/orch/log.log` (xray log, MSK), canon.proxy-dead-rc2, canon.proxy-no-net. Details are redacted.

- **17:58 window: signature (i).** 99 lines `REALITY: received real certificate` and one `remote error: tls: illegal parameter` (packet-up, 17:59). The running config had `fingerprint=randomized` and a leastLoad balancer over one outbound. Cause: the stale pre-1.0.0 daemon, installed from an unversioned 0.1.0 DMG renamed to 1.0.6 (canon.proxy-dead-rc2, chain c, a, b). HEAD cannot emit that config. It is not DPI: DPI shows resets after the handshake, not the dest certificate. Both stream-up and packet-up failed because the old builder rebuilt the same bad fp each time.
- **13:31-13:34 window: path outage.** Four carousel all-fail runs. Each took about 12 s (2 rounds of a 6 s per-candidate timeout, all timeouts). The config that passed at 13:30 was byte-identical to the four failing ones. The host could not reach the server for about 3 min, with a flapping third-party VPN default route. Not a signature in the table: no `real certificate`, no reset after handshake. Matches canon.proxy-no-net window B. Fracture applied no OS proxy, which was correct.
- Also in the log: 11:18-11:19 is the same signature (i) from the stale 1.0.3 config (canon.proxy-no-net window A). Fixed on main.

## 4. After operator smoke of 1.0.6 (TODO)

TODO. No data yet. When the operator supplies a new log from the correct 1.0.6 install, first check the live `xray-config.json` shows `fingerprint=firefox` and `balancers=null`. If it does, grep `xray-error.log` for `real certificate` and `illegal parameter` (row i: if still present with firefox, suspect pbk/sid/skew/dest, not DPI) and for reset or timeout after the handshake (row ii). Run the bulk-probe check for row iii. Do not fill this section until that log exists.

## 5. Future FIX candidates

No product code in this task. Titles only.

| Title | Row | Crate / file | Golden-test idea |
|---|---|---|---|
| Typed REALITY failure classification from xray stderr | i, v | `crates/proxy-service/src/runtime/engine.rs` (log parse), `crates/proxy-core/src/error.rs` | Fixtures: log snippets with `real certificate`, `illegal parameter`, `protocol version not supported` map to distinct `IpcErrorKind`; redaction asserted. |
| Post-handshake reset vs freeze classifier in the probe result | ii, iii | `crates/proxy-core/src/xray/connect/plan/verdict.rs`, `crates/proxy-probe` | Candidate result with small ok and bulk short read gives "freeze"; reset-after-connect gives "reset". |
| Reorder or drop `K_FRAG` when DPI reassembly is known | ii | `crates/proxy-core/src/xray/connect/plan/mod.rs` | Planner golden: with a "reassembling" hint, c2 is absent and the order is stable. |
| Optional ECH knob for `security=tls` with config list | iv | `crates/proxy-core/src/protocol/vless.rs` | Golden JSON: `echConfigList` present only when the link carries it; REALITY output unchanged. Needs server cooperation. |
| Service version check against bundled stamp | i (cause) | `apps/fracture-multiplatform/tauri/macos/service.rs` | Fake service reporting a lower version is flagged stale (canon.proxy-dead-rc2). Out of this research task. |

## 6. Sources

- Lantern corpus, Iran 2026 advanced DPI (paper): https://corpus.lantern.io/papers/2026-pooribitwise-iran-advanced-dpi/
- Lantern finding, REALITY RST flood after handshake: https://corpus.lantern.io/findings/2026-pooribitwise-iran-advanced-dpi__iran-reality-rst-flood-handshake/
- Lantern finding, TCP reassembly defeats fragmentation: https://corpus.lantern.io/findings/2026-pooribitwise-iran-advanced-dpi__iran-dpi-tcp-reassembly-defeats-fragmentation/
- Lantern finding, blocking timescales: https://corpus.lantern.io/findings/2026-pooribitwise-iran-advanced-dpi__iran-blocking-timescales-2026/
- XTLS REALITY (server implementation): https://github.com/xtls/reality
- GFW Report / USENIX Security 2023, fully encrypted traffic detection (context for first-packet heuristics; says nothing about 16 KB): https://www.usenix.org/conference/usenixsecurity23/presentation/wu-mingshi
- Xray-core source at v26.3.27: `third_party/xray-core` (cited inline).

Unverified (no primary source read): the "freeze after about 16 KB" threshold (row iii); that XTLS/Xray-core issues document "received real certificate" for bad uTLS rolls (this note relies on the code path and the lead A/B, not on an issue); any net4people/bbs thread; ECH on REALITY; server-side acceptance of xmux patterns; Lantern findings reproduced on Fracture's own profile.
