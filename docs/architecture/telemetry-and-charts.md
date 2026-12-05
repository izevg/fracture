# Telemetry, Live Ping, Path Comparison & Charting Architecture

## 1. Runtime Metrics Contract & Units

- Wire fields `RuntimeMetricsSnapshot.rx_bps` and `tx_bps` (plus `AndroidVpnMetricsSample`) remain **bytes/second** for IPC backward compatibility.
- The UI formats throughput strictly as **bits/second (`bytes/sec * 8`)** via `formatBitrateParts` / `formatBytesRate` (`bps`, `Kbps`, `Mbps`, `Gbps`), eliminating both the previous 8× unit error and sub-Mbps `0.0 Mbps` underflow.
- Additive session & freshness fields on `RuntimeMetricsSnapshot`:
  - `session_id`: unique per connection/engine/profile/mode/path lifecycle.
  - `seq`: monotonic sample sequence within `session_id`.
  - `ping_sampled_at`: Unix epoch ms when `ping_ms` itself was freshly measured.
  - `connected_since`: Unix epoch ms when the active session became connected (for session uptime).
- Freshness & Reset guarantees:
  - Both Desktop (`proxy-service/src/telemetry/sampler.rs`) and Android (`VpnMetricsStore.kt`) compute `dt` and staleness using monotonic clocks (`Instant` / `SystemClock.elapsedRealtime()`) so NTP/wall-clock jumps cannot break rates or mask staleness.
  - `ping_ms` expires after `PING_STALE_AFTER_MS` (`35s`) or clears immediately on probe failure; dead `observatory` entries (`alive: false`) are never reported.
  - Disconnect, abort, revoke, or service teardown resets metrics immediately on backend and frontend (`useMetricsStream.ts`), while brief screen unmounts during tab switching preserve the active session's ring history (and Desktop seeds its 60-sample ring via `GetMetricsHistory`).
  - `useMetricsStream.ts` runs a client-side monotonic staleness timer (`METRICS_STALE_AFTER_MS = 15s`) so push streams (Android during `reconnecting` or silent stalls) transition accurately from `live` to `stale`.

## 2. Live Android Ping & Desktop Relay Ping

- **Android (`AndroidTunnelPingProbe.kt` + `RelayEgressPlan.kt`):**
  - Android strips Xray's `metrics` expvar endpoint (to prevent Go `expvar` double-publish panics across in-process restarts) and excludes the Fracture app UID from the TUN via `addDisallowedApplication`, so direct app sockets would bypass the VPN.
  - `AndroidTunnelPingProbe` injects a loopback-only, fixed-destination `dokodemo-door` inbound (`127.0.0.1:<ephemeral>` → `connectivitycheck.gstatic.com:443`) routed with top priority to the active outbound/balancer on Direct sessions, or reuses `RelayEgressPlan`'s verified loopback forward on Relay sessions (seeding initial `ping_ms` directly from post-establish verification).
  - Periodic probes run on a dedicated `fracture-vpn-ping` single-thread executor (10s Direct / 15s Relay foreground, 30s background) so they never block 1s byte-counter ticks or the main thread.
  - Unread `burstObservatory` is stripped on Android configs without balancers and on Android relay configs (matching Desktop) to eliminate wasted probes on signaling relay connections.
- **Desktop Relay & Early-Connect Ping (`proxy-service/src/telemetry/metrics.rs`):**
  - When `/debug/vars` has no `ping_ms` (e.g., Desktop Relay sessions where `burstObservatory` is stripped, or right after connect before the first 30s observatory cycle), a serialized, paced (≥15s) `proxy_probe::probe_latency_ms` check probes `gstatic/generate_204` through `socks5h://127.0.0.1:<local_port>`.

## 3. Speed and latency comparison across connection paths

- Contract types (`TransportPathKind`, `PathAvailability`, `PathProbeState`, `TransportPathMetrics`, `TransportPathsSnapshot`) and deterministic scoring (`summarize_path_probe`, `recommend_transport_path`) live in `crates/proxy-core/src/telemetry/paths/` and export to TypeScript via `ts-rs`.
- **Permitted & Configured Paths Only:**
  - Paths are strictly derived from the installed subscription and committed, verified, unexpired `ManifestV1` bindings matched by `(profile_identity, outbound_digest)`.
  - The ICE Signaling Channel and WebRTC Signaling Channel are only probed when `allow_relay_fallback` consent is enabled and supported on the current platform/mode; otherwise they are surfaced transparently as `consent_required` or `unsupported_on_platform`.
- **Apples-to-Apples Speed & Latency:**
  - Connection probes prioritize startup time. On-demand comparison measures small-target median latency (`ping_ms`) and 256 KiB bulk download speed (`download_bps`, bytes/sec) for each permitted path.
  - Desktop runs comparison probes on isolated ephemeral loopback ports off the command actor (never mutating OS system proxy or blocking `GetStatus`/`Disconnect`).
  - Android exposes `get_android_transport_paths` at any time and runs `compare_android_transport_paths` cleanly when disconnected (respecting libXray's single in-process instance constraint).

## 4. Charting Library Evaluation: Recharts vs Purpose-Built Neo-Vortex SVG

### Evaluated Option: Recharts (v3.x)

| Criterion | Recharts v3 | Purpose-Built Neo-Vortex SVG (`features/telemetry/charts/`) |
| --- | --- | --- |
| **Bundle & dependency weight** | Adds `@reduxjs/toolkit`, `react-redux`, `reselect`, `es-toolkit`, `immer`, and `d3-*` (~180–250 KB+ minified JS, ~60–80 KB gzipped) to both Desktop tray WebView and Android APK WebView — nearly doubling Fracture's lean UI bundle. | **0 extra dependencies** (~4 KB gzipped pure TS + SVG). |
| **React 19.3 + TS 7 + Vite `safari13`** | v3 supports React 19, but introduces third-party typing and bundling surface across `safari13` / Android 9 WebView (`minSdk 28`). | Native React 19 + strict TS 7 + standard SVG 1.1 across all WebViews. |
| **Motion & paint budget** | Defaults to JS `requestAnimationFrame` SVG animations (`isAnimationActive`), bypassing CSS `prefers-reduced-motion` and violating Fracture's desktop dashboard paint-budget rule on every 1–3s tick unless manually disabled per series. | Zero continuous JS animation loops; 100% compliant with `prefers-reduced-motion` and finite paint-budget tests. |
| **Layout & Testing (`jsdom` + Stryker)** | `ResponsiveContainer` depends on `ResizeObserver` + async layout pass (0×0 flash on tray open; requires ResizeObserver mocks/fixed wrappers in Vitest `jsdom` and slows Stryker mutation testing). | Pure, deterministic geometry functions (`scale.ts`), instant first-frame paint, trivial 100% unit & mutation testing in `jsdom`. |
| **Feature fit** | Broad general-purpose charting (pie, radar, treemap, sankey — unused here). | Exact fit for Fracture's HUD: 0-anchored nice Y-axis ticks, shared RX/TX scale, average ping reference line, single-point markers, gap breaks, hover + keyboard (`ArrowLeft`/`ArrowRight`) inspection crosshair, and explicit `stale`/`no_data` visual treatment. |

### Decision

**Rejected Recharts** in favor of a zero-dependency, pure-geometry Neo-Vortex SVG chart kit (`src/features/telemetry/charts/scale.ts` + `TelemetryChartCard.tsx`) plus dedicated horizontal comparison bars (`src/features/telemetry/paths/TransportPathComparison.tsx`). Re-evaluate Recharts only if Fracture adds complex multi-pane analytics dashboards (histograms, zoomable multi-day logs, or categorical breakdowns) where a general charting grammar pays back its bundle and runtime cost.
