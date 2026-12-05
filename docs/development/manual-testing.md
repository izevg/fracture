# Manual testing

Scope: manual verification before a release: web-mock/CDP smoke, on-machine smoke, and the release smoke matrix.

## Desktop Storybook

After installing the app dependencies, run these commands from `apps/fracture-multiplatform`.

```bash
pnpm storybook
pnpm exec playwright install chromium
pnpm test:storybook
pnpm build-storybook
```

The Storybook test panel and `pnpm test:storybook` run the same Chromium suite. `pnpm test` runs the app's jsdom suite. Run the web-mock smoke below to verify application state and IPC wiring.

### macOS connection screen CPU

On 2026-11-28, both app builds ran as isolated ad-hoc copies on the same arm64 Mac with macOS 26.5.2. Each displayed the connected foreground dashboard and read the same live Proxy service through an IPC socket that allowed only reads. After four seconds of warm-up, CPU was measured from process time across four five-second windows.

| App build | Tauri | WebKit WebContent | WebKit GPU | Combined |
| --- | ---: | ---: | ---: | ---: |
| `1.0.7` (`8593dcc`) | 5.76% | 23.87% | 18.97% | 48.43% |
| `1.1.0-rc.1` (`980dee5`) | 1.46% | 4.09% | 0.39% | 5.84% |

Values are percentages of one CPU core. The combined column is the median of the summed process times per window. The service PID, system proxy settings and default routes matched before and after the comparison. The [connected Storybook case](../../apps/fracture-multiplatform/src/platforms/desktop/stories/ConnectionScreen.stories.tsx) checks that the four animations that trigger repaint stop after one cycle.

## macOS Tunnel on Tahoe

On 2026-11-28, the arm64 DMG for `1.1.0-rc.3` (`d2beec3`) started its bundled service and Xray in an isolated macOS Tahoe VM. The REALITY server was reachable on the guest's physical gateway, which also exercised reuse of the existing on-link route. A separate HTTPS request passed through the Tunnel and appeared in the REALITY server access log. The guest reported its TUN interface and DNS override.

Repeat the connection before each teardown check. Disconnect, `SIGKILL` followed by launchd recovery, and launchd service stop each restored the guest's route, DNS and proxy snapshots. The host's proxy and default gateway matched their pre-test values.

The rebuilt arm64 `1.1.0-rc.4` DMG (`30f0699`) passed the same Tunnel checks, including independent HTTPS and restoration after all three teardown paths.

The arm64 `1.1.0` release candidate from GitHub Actions also passed all three scenarios in Tahoe. The VM reported its native TUN and DNS override. The REALITY server observed an independent HTTPS request on each connection. The host proxy and default route matched their baseline after the test.

## Linux amd64 release package

On Ubuntu 22.04 amd64, the `1.1.0` DEB installed and started the system service. The packaged GNOME companion applied the proxy settings in an isolated user session. Independent HTTP and HTTPS requests passed through Proxy, and Disconnect restored the dconf snapshot. Tunnel passed HTTPS and DNS and restored routes and resolver state after Disconnect, an Xray crash and a service stop. The AppImage runtime reported its version on the native amd64 runner.

## WebRTC Signaling Channel release verification

The `1.1.0-rc.3` arm64 DMG's bundled Xray and relay sidecar passed an isolated Proxy test through a live WebRTC Signaling Channel. The legacy subscription returned HTTP 200 to an ordinary request. The same Xray profile passed an independent HTTPS check directly before the canary and through the signaling channel during the canary. The temporary relay established a connection to the configured Xray backend. The rollback removed the temporary service and its files. Existing listener, process and configuration checks matched the baseline.

In a separate Tahoe VM, the packaged macOS service installed an HTTPS subscription from the temporary publisher and used the signaling channel in Proxy mode. An independent HTTPS request returned 200 with the direct routes rejected by the guest. The disconnect command succeeded. The guest's post-disconnect proxy summary differed from the pre-connect summary and requires a separate restoration check. The host network and VPS baseline checks passed.

The signed Android `1.1.0-rc.3` APK installed over the signed `rc.2` APK and preserved the application UID, first-install time and completed onboarding state. In a separate disposable emulator, the signed `rc.3` APK imported the authorized HTTPS subscription. After the emulator rejected direct traffic, the app offered the relay. Accepting the offer brought up its VPN interface and an independent HTTPS request returned 204 with the direct-endpoint block still in place. The harness timed out locating the disconnect control. It then cleared the app data and removed the temporary device rules and server services. The legacy direct checks passed afterward.

### macOS Proxy restoration

On a clean Tahoe VM, `rc.3` disabled HTTP, HTTPS and SOCKS after Disconnect. It left behind three disabled flags and the Fracture endpoints in preferences where the keys had previously been absent.

The fixed service, built from the `rc.3` source with the macOS restoration fix applied, preserved original key values and absent keys. An isolated Tahoe VM verified persistent preferences and the live `scutil --proxy` summary after Disconnect. With a preconfigured HTTP and HTTPS endpoint, a PAC URL and a bypass list, both checks also passed after a service crash followed by launchd recovery and after a service stop. The host proxy and default gateway matched their pre-test values.

The installed arm64 `1.1.0-rc.4` DMG (`30f0699`) passed the same Proxy restoration checks in a clean Tahoe VM. The installer passed the DMG permission, build stamp and bundled binary checks.

The `rc.4` Android APK imported the authorized subscription, detected the signaling channel and offered it after Direct failed. It returned independent HTTPS 204 with direct traffic still denied. Disconnect from the dashboard removed the VPN interface and routes and returned the screen to its disconnected state. The temporary publisher and relay were removed, and the legacy direct checks passed after rollback.

On macOS `rc.4`, the packaged service accepted the subscription and completed Connect with the direct routes blocked. The independent HTTPS probes timed out in two attempts. Disconnect restored the guest proxy and resolver settings in both attempts. The legacy direct checks passed before and after the canaries.

The `1.1.0` GitHub Actions DMG passed the live signaling channel check in Tahoe. With the direct endpoint routes rejected, three independent HTTPS requests returned 204, 200 and 200. The temporary relay reached the configured Xray backend. Disconnect restored the guest proxy and resolver settings. The temporary services stopped, and ordinary Xray clients passed their direct checks before and after the canary.

The signed `1.1.0` Android APK installed over `rc.4`, launched and preserved notification and VPN permissions. The APK and AAB both verified against the certificate used for `rc.4`.

## Release smoke matrix

| Platform | Install | Enable and disconnect | Rules apply | Sleep/wake recovery | Uninstall restores proxy |
| --- | --- | --- | --- | --- | --- |
| macOS (arm64) | DMG, Login Items approval | required | required | required | required |
| Windows (x64) | MSI, service starts | required | required | required | required |
| Linux (deb) | `dpkg -i`, group membership, service active | required | required | required | required |
| Android (universal APK) | sideload, VPN permission | connect/disconnect | n/a | network change | n/a |

Record the build version, OS version and result per row in the release PR.

# Web-mock and CDP smoke

Rule: **UI changes go through web-mock CDP smoke before any native binary.**  
Order is mandatory:

1. `pnpm dev:web` + CDP scenarios in this runbook  
2. Only then `cargo tauri dev` / tray binary / device smoke  

Related: [manual-testing.md](manual-testing.md) (on-machine / native verification after this gate).

---

## 1. Web-mock smoke (mandatory before binary)

### Why

`pnpm dev:web` runs the Vite SPA with mock IPC (`VITE_MOCK_IPC=true`). You can exercise desktop/mobile shells, fixtures, and UI regressions **without** building Tauri, starting `proxy-service`, or installing a device VPN.

Native (`cargo tauri dev`) is for IPC, OS proxy, sleep/wake, and Android VPN — not the first place to debug React UI.

### Prerequisites

Use Node 22.22.2 or later in the Node 22 line, Node 24.15.0 or later in the Node 24 line, or Node 26 and later. CI uses Node 24.

```bash
cd apps/fracture-multiplatform
pnpm install
pnpm dev:web
# → http://localhost:1420
```

- Dev server must be up before CDP navigate.
- Surface/scenario via query: `?surface=desktop|mobile&scenario=<name>`.
- Known scenarios include: `connected`, `configured-offline`, `wizard-first-run`, `reconnecting`, `no-subscription`, `error`.

### Gate (DoD)

| Check | Pass if |
|-------|---------|
| Dev server | `http://localhost:1420` serves the app |
| Mock path | No blocking “Tauri only” toast; discreet mock/dev banner OK |
| CDP smoke (§2) | All applicable bug scenarios PASS |
| Binary | Only after §2: `cargo tauri dev -p fracture-multiplatform` (or tray binary) |

**Fail the gate** if UI work is validated only on `cargo tauri dev` / device without a prior web-mock + CDP pass for the changed surface.

---

## 2. CDP scenarios (all 6 bugs)

Use **cursor-ide-browser** MCP (or equivalent CDP): `browser_navigate` → `browser_snapshot` / `browser_take_screenshot` → assert.  
Base URL: `http://localhost:1420`.

### Bug 1 — Wizard must not reopen when already configured (offline)

**DoD case is `configured-offline`, not only `connected`.**  
Subscription + profile present, proxy/VPN off — wizard must stay closed and onboarding should auto-complete.

| Step | Action | Assert |
|------|--------|--------|
| 1 | `browser_navigate("http://localhost:1420?surface=desktop&scenario=configured-offline")` | Page loads |
| 2 | `browser_snapshot` | Setup wizard **not** visible (no first-run wizard chrome) |
| 3 | Snapshot | Connection (or main configured) UI visible — e.g. profile / connection affordances, not empty onboarding |

**Falsifies:** wizard auto-opens on cold start when subscription+profile exist but proxy is off.

### Bug 1 — First-run still opens wizard

| Step | Action | Assert |
|------|--------|--------|
| 1 | `browser_navigate("http://localhost:1420?surface=desktop&scenario=wizard-first-run")` | Page loads |
| 2 | `browser_snapshot` | Setup wizard **visible** (subscription / first-run steps) |

**Falsifies:** wizard never opens for a true first-run.

### Bug 2 — macOS wake (manual; not CDP)

CDP cannot drive `NSWorkspaceDidWakeNotification`. Validate on a **macOS** build after web-mock UI gate:

1. `cargo tauri dev` (or release tray) with proxy connected / streams live.
2. Sleep ≥ 1 minute → wake.
3. Within ~5s: UI paints (no white screen), status refreshes, log/metrics polling recovers.
4. Optional: confirm Rust log emits `system-did-wake`; frontend handler runs without unnecessary `reload` when rAF paints.
5. Unit smoke (macOS hosts only): `macos_wake::tests::system_did_wake_event_name_is_stable` — module is `cfg(all(desktop, target_os = "macos"))`, so Linux CI never compiles/runs it.

**Falsifies:** white screen, hung UI, or permanent polling deadlock after wake.

Windows wake is out of scope — see §3.

### Bug 3 — Android reconnecting: toggle not disabled; Stop works

| Step | Action | Assert |
|------|--------|--------|
| 1 | `browser_navigate("http://localhost:1420?surface=mobile&scenario=reconnecting")` | Mobile shell, reconnecting state |
| 2 | `browser_snapshot` | Connection toggle **not** `disabled` (visual busy/spinner OK; clickable) |
| 3 | `browser_click` toggle (Stop / disconnect) | Mock path invokes stop (`stopAndroidVpn` / equivalent); state leaves stuck reconnecting toward disconnected |

**Falsifies:** toggle `disabled` while `reconnecting`, so user cannot stop.

### Bug 4 — Portrait: buttons stay in viewport

| Step | Action | Assert |
|------|--------|--------|
| 1 | Set viewport **360×640** (or equivalent portrait 360px width) | — |
| 2 | Navigate mobile surface with long CTAs (e.g. Subscriptions / wizard save: «Сохранить подписку и профиль») | Prefer `?surface=mobile` + scenario that shows those buttons |
| 3 | `browser_take_screenshot` + bounding boxes | Primary buttons fully inside viewport (0…360); not clipped by `overflow-hidden` / nowrap |

**Falsifies:** long uppercase labels clipped off-screen in portrait.

### Bug 5 — Profiles vs transport on Advanced

| Step | Action | Assert |
|------|--------|--------|
| 1 | `browser_navigate("http://localhost:1420?surface=mobile&scenario=connected")` | Connected mobile UI |
| 2 | Navigate to **Advanced** | Screen opens |
| 3 | `browser_snapshot` | Heading **«Настройки транспорта»** (not «Профили конфигурации») |
| 4 | Snapshot | Link / control to **Connection** for profile management («Управление профилем» / navigate to Connection) |

**Falsifies:** Advanced still labeled as config profiles with no path to Connection profiles.

### Bug 6 — User-facing copy: no jargon / roadmap filler

| Step | Action | Assert |
|------|--------|--------|
| 1 | `browser_navigate("http://localhost:1420?surface=desktop&scenario=connected")` | Desktop connected UI |
| 2 | Walk primary screens reachable from Connection (wizard closed) | Snapshot / extract visible text |
| 3 | Grep user-facing strings | **0** matches for `пока не`, `IPC`, `overlay` (case-sensitive as shown) |

Also fail if visible roadmap filler such as «будут доступны» / «Запланировано» remains in those flows (same cleanup bar).

**Falsifies:** tech jargon or “coming later” copy still shown to users on desktop connected path.

### Quick CDP matrix

| Bug | URL / method | Pass |
|-----|----------------|------|
| 1a | `...?surface=desktop&scenario=configured-offline` | No wizard |
| 1b | `...?surface=desktop&scenario=wizard-first-run` | Wizard open |
| 2 | Manual macOS sleep/wake | UI recovers |
| 3 | `...?surface=mobile&scenario=reconnecting` | Toggle enabled; Stop works |
| 4 | mobile + viewport 360px | Buttons in viewport |
| 5 | mobile `connected` → Advanced | «Настройки транспорта» + Connection link |
| 6 | desktop `connected` | grep 0: «пока не», «IPC», «overlay» |

---

## 3. Known gaps

| Gap | Status | Notes |
|-----|--------|-------|
| **Windows wake recovery** | Future | Bug 2 is macOS-only (`NSWorkspace` / `system-did-wake`). Windows needs `WM_POWERBROADCAST` / session notifications — not in this milestone. |
| **`kill_switch` / `tun_per_app` UI toggles** | Future | Capability / `FeatureScope` model may expose them as client-only features; product toggles in UI are not required for this QA gate. Smoke does not assert interactive kill-switch or per-app TUN controls. |

Do not treat these gaps as failures of §1–§2.

---

## On-machine smoke checklist


Run after `scripts/check.sh` passes and a **dev** install is in place (or local dev sockets). Production distributive smoke is defined in [Architecture overview](../architecture/overview.md). Install tiers: [install-paths.md](../architecture/install-paths.md).

**UI / web-mock gate (required first):** before this checklist or `cargo tauri dev`, pass [manual-testing.md](manual-testing.md) §1–§2 (`pnpm dev:web` + CDP). Native rows below assume that gate already passed for the surfaces under test.

Platform: macOS / Windows — check applicable rows only.

## Prerequisites

- [ ] **Web-mock CDP smoke** per [manual-testing.md](manual-testing.md) — PASS (mandatory before manual / `cargo tauri dev`)
- [ ] Service running (launchd `io.fracture.service` / Windows `FractureService` / `cargo run -p proxy-service` with dev env)
- [ ] Xray available (bundled via release build, `./build/xray/build.sh`, `FRACTURE_XRAY`, or dev Homebrew in debug builds)
- [ ] Tray running (`cargo run -p fracture-multiplatform` or release `fracture` binary)

## Core flow

| Step | Action | Expected |
|------|--------|----------|
| 1 | Install subscription (Settings → URL → Install) | Progress reaches **done**; profile count ≥ 1 |
| 2 | **Enable Proxy** (tray toggle) | Status **Connected**; listener on configured port |
| 3 | **GetStatus** / tray badge | `engine.listening=true`, `proxy.enabled=true` |
| 4 | **Disable Proxy** | Status **Disabled**; OS proxy off or restored |
| 5 | **Restart Engine** (with valid xray config) | Returns OK; listener still up |
| 6 | **Update Subscription** | Progress + metadata updated |

## Rules

| Step | Action | Expected |
|------|--------|----------|
| 7 | Add whitelist entry → **Apply** | Dry-run summary shown; confirm → OK |
| 8 | Add bypass entry → **Apply** | Xray config regenerated; OS bypass updated on next enable |
| 9 | Invalid rule (empty domain) → **Apply** | Error; previous rules remain active |

## Resilience

| Step | Action | Expected |
|------|--------|----------|
| 10 | Service restart while proxy enabled | After launchd/SCM restart: tray reconnects; disable still works |
| 11 | Invalid subscription URL → Install | Error phase; existing xray config unchanged |
| 12 | Uninstall script | Proxy disabled before service removed |
| 13 | Desktop sleep/wake with proxy enabled | Tray auto-restarts engine or shows actionable recovery error; no silent stale OS proxy |
| 14 | Android Wi‑Fi/mobile handover with VPN on | Status `reconnecting` then `connected`; no subscription re-download |
| 15 | Android Doze / process kill with VPN on | Foreground service sticky-restart reconnects from persisted config |
| 16 | Delete subscription while Android VPN is active | VPN stops, persisted desired config cleared, no ghost reconnect on next wake |
| 17 | Delete subscription while Android VPN is already disconnected | `user_wants_vpn=false`, persisted config removed, status remains stable |
| 18 | Open Connection/Advanced logs and use **Copy** action | Clipboard gets sanitized lines (tokens/UUID/paths masked) |
| 19 | Observe telemetry with `/debug/vars` unavailable | Snapshot source falls back to `os_fallback` (RX/TX still updated) |
| 20 | Android 13+ with notifications disabled → try connect | Start is blocked with actionable message to enable app notifications |

## Sleep / wake and network recovery

### Desktop

1. Enable proxy and confirm **Connected** (`engine.listening=true`).
2. Put machine to sleep (or close laptop lid) for ≥ 1 minute; wake.
3. Within ~30s tray should either:
   - restore **Connected**, or
   - show **Error** with `recovery_message` (e.g. stale OS proxy hint) — not a false Connected state.
4. Open Settings → Connection: recovering state shows info panel; unrecoverable shows error panel with tray action hint.
5. Optional: kill `xray` while proxy enabled — poller should attempt `RestartEngine` (max 3 attempts, 30s cooldown).

### Android

1. Install subscription, connect VPN, confirm **connected**.
2. Toggle airplane mode off/on or switch Wi‑Fi ↔ mobile data.
3. Expect `reconnecting` banner, then **connected** without re-installing subscription.
4. `adb shell dumpsys deviceidle force-idle` then `force-exit` (or wake device): tunnel restores or shows disconnected/reconnecting — not `no_subscription`.
5. User **Stop** during reconnect cancels auto-reconnect; revoke clears persisted desired config.
6. Delete subscription after a successful connect; verify no reconnect attempt after process restart.

See [troubleshooting.md — Sleep and network recovery](troubleshooting.md#sleep-and-network-recovery).

## Platform checks

**macOS**

```bash
nc -z 127.0.0.1 12334
scutil --proxy
networksetup -getwebproxy Wi-Fi
```

**Windows**

```powershell
Test-NetConnection 127.0.0.1 -Port 12334
netsh winhttp show proxy
```

## Sign-off

| Field | Value |
|-------|-------|
| Date | |
| OS version | |
| Tester | |
| Result | PASS / FAIL |
| Notes | |
