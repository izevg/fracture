# Android VPN v2 contracts

Scope: Android VPN lifecycle contract between Rust and Kotlin.

Types live in `crates/proxy-core/src/config/mobile.rs` and
`crates/proxy-core/src/xray/config/`. The transition table is the Rust
function `android_vpn_transition`. Kotlin mirrors it via the generated fixture
`apps/fracture-multiplatform/gen/android/app/src/test/resources/vpn_transitions.json`.

## Ownership

| Concern | Owner | Must not |
| --- | --- | --- |
| Xray JSON + `XraySessionSpec` | Rust (`build_android_session_spec`) | Kotlin re-parse MTU / DNS / metrics port / inbound tag |
| VPN lifecycle state | `FractureVpnService` (single writer) | Plugin writes except prepare `PERMISSION_*` |
| Prepare permission results | `AndroidVpnPlugin` | Plugin start/stop/teardown status writes |
| Status `seq` | Service (`VpnStatusStore`) | Client-supplied seq |

## XraySessionSpec

Kotlin wire: **camelCase**. Produced by Rust and passed to `startVpn` instead of a bare config string.

| field | type | source |
| --- | --- | --- |
| `configJson` | string | `build_xray_config` with `AndroidTun` |
| `metricsPort` | u16 | `metrics_listen_port(port)` = same listen embedded in JSON |
| `inboundTag` | string | `XrayInboundProfile::AndroidTun` → `tun-in` |
| `mtu` | u16 | `ANDROID_TUN_MTU` (`9000`) — same as inbound `settings.MTU` |
| `dnsServers` | string[] | `TUNNEL_DNS_SERVERS` (`1.1.1.1`, `8.8.8.8`) — same addresses as JSON `dns.servers` |
| `tunAddressV4` | string | `ANDROID_TUN_ADDRESS_V4` (`10.8.0.2`) |
| `tunAddressV6` | string \| null | `ANDROID_TUN_ADDRESS_V6` (`fd00::2`) |
| `logLevel` | string | `config.log.loglevel` |
| `sessionId` | string | UUID v4 |

Constants are defined once in `xray/config/`. `VpnTunBootstrap.kt` copies are debt to delete.

## AndroidVpnState

`disconnected | preparing | connecting | connected | reconnecting | disconnecting | permission_denied | permission_required | revoked | another_vpn_active | no_subscription | xray_runtime_missing | error`

Single Rust definition. `android_vpn_plugin.rs` re-exports `proxy_core::AndroidVpnState`.

## AndroidVpnEvent

`prepare_requested | permission_granted | permission_denied | start_requested | tunnel_established | core_ready | network_lost | network_restored | reconnect_gave_up | stop_requested | teardown_complete | revoked | start_failed`

## VpnLifecycleSequencer (Kotlin service)

Runtime decisions live in `VpnLifecycleSequencer.decide`. The Rust oracle /
`vpn_transitions.json` follow this contract.
Status wire shape is unchanged (`seq`, `session_id`).

**Writers:** `FractureVpnService` is the only writer of
`connecting | reconnecting | disconnecting | connected`. `AndroidVpnPlugin`
persists desired connection + config and dispatches `ACTION_START` /
`ACTION_STOP`. It may emit a transient UI-only "requested" observation but
must not write those four states (it may still write `permission_*`,
`no_subscription`, and start-dispatch `error`).

### Sequencer events

| Event | Who | Meaning |
| --- | --- | --- |
| `START` | User / plugin `ACTION_START` | Establish a new session |
| `RECONNECT` | Service auto-reconnect / sticky restart | Re-establish after network loss |
| `STOP` | User `ACTION_STOP` | Always honored; never filtered by session id |
| `PREPARE_GRANTED` / `PREPARE_DENIED` | Plugin prepare | Permission only |
| `STICKY_RESTART` | `onStartCommand(null)` | Desire-gated restart |

### START / RECONNECT rules

| From state | Event | Action |
| --- | --- | --- |
| `connected` | `START` or `RECONNECT` | `REJECT_START_SESSION_EXISTS` (live TUN) |
| `connecting` | `START` | `NO_STATUS_CHANGE` (same request already in progress) |
| `disconnected` / `permission_*` / `error` / … | `START` | `ACCEPT_START` |
| `reconnecting` or `disconnected` | `RECONNECT` | `ACCEPT_START` |
| `disconnecting` or `tearingDown` | `START` / `RECONNECT` | `REJECT_START_TEARDOWN` (service retires the START and finishes the stop if no session/pending START) |

`sessionExists` means **live established** (`connected` only). `connecting` and
`reconnecting` are in-progress, not a live session.

### Desire seq ownership

- The **plugin is the only writer of user desire.** `VpnStatusStore.persistDesiredConnection` (ON) and `clearDesiredConnection` (OFF) each bump a persisted `desire_seq: Long` and return it. The plugin puts it on the intent as `EXTRA_DESIRE_SEQ` for both `ACTION_START` and `ACTION_STOP`.
- `stopVpn` **always** dispatches `ACTION_STOP` (idempotent; no state precondition). The service records the highest STOP seq on main; a START task whose seq is `<=` that value (or that runs after `destroyRequested`) ends without `establish()` and writes nothing.
- A user STOP never touches desire. Service give-up paths (reconnect timeout, retry cap, revoke, fatal start errors) call `clearDesiredConnectionIfSeq(sessionDesireSeq)`, which clears only if the stored seq still equals the seq of the START that created the session.
- Each session stores the `startId` and desire seq of the START that created it; reconnect/give-up/teardown reuse them.

### STOP / startId / FGS

- User `STOP` never returns `IGNORE_STALE_SESSION`.
- `stopSelfResult(startId)` is called after every teardown (user STOP uses its own startId; give-up paths use the session's startId). It is a no-op when a newer START was delivered.
- `stopForeground` runs only if `latestEnqueuedStartId <= sessionStartId` (`VpnServiceLifecycle.shouldRemoveForegroundAfterStop(sessionStartId, latestEnqueuedStartId)`).
- `onDestroy` sets `destroyRequested`, then enqueues one final lifecycle task (cleanup decision over executor-side state, teardown, metrics clear, unbind) and calls `lifecycleExecutor.shutdown()`. Main never blocks (`awaitTermination`/`shutdownNow` removed).
- `XrayRuntime.waitUntilStopped` keeps the TUN fd until Go reports stopped or a 3s budget elapses (error log); an interrupt does not close it early.
- `runOnLifecycle` catches `Throwable`: log, `ERROR` "Ошибка VPN-сервиса", teardown; never rethrown.
- Event set / transitions table above equals `VpnLifecycleSequencer.kt`. `QUEUE_START_AFTER_BARRIER` / `TEARDOWN_COMPLETE` / `START_AFTER_BARRIER` were removed (unreachable on the serial executor); teardown+START is an explicit `REJECT_START_TEARDOWN`. Every START that does not become a session is retired from `PendingStartTracker`; foreground removal and `stopSelfResult` are decided from pending STARTs + newest delivered startId. `onRevoke` sets `revokePending` so the destroy task keeps `REVOKED` and clears desire. `XrayRuntime.start` returns an owner token; `stop(owner)` is a no-op for a stale owner; destroy cleanup uses only own TUN / held token.

## Transition oracle

`android_vpn_transition(state, event) -> Option<state>`. `None` = rejected (no write).

Invariants (tested):

- `stop_requested` from `preparing | connecting | connected | reconnecting` → `disconnecting` (UI Stop never dead-ends). Idempotent on `disconnecting`.
- `permission_granted` from `preparing` → `disconnected` (prepare does **not** start).
- `start_requested` from `connected` → `None` (do not re-establish over a **live** session). `connecting` is in-progress for the same request (Kotlin: `NO_STATUS_CHANGE`). `reconnecting` accepts first-class `RECONNECT` (Kotlin: `ACCEPT_START`). `disconnecting` → `None` (Kotlin `REJECT_START_TEARDOWN`; plugin desire-seq replays).
- `writer_entries` (fixture top-level array of `{state, writer, cause}`): entries into `no_subscription`, `another_vpn_active`, `xray_runtime_missing` are writer-owned, not oracle transitions (`start_failed` is unclassified). Each has a `teardown_complete → disconnected` exit and a `start_requested → connecting` retry in the oracle.
- Every state has a path to `disconnected`.

`start_failed` is unclassified: `connecting` → `error`, `reconnecting` → `reconnecting`. Classified terminals (`no_subscription`, `another_vpn_active`, `xray_runtime_missing`) are written by the service/plugin when the failure class is already known — they are not inferred from the 2-tuple.

## AndroidVpnStatusEvent

Snake_case on the wire (matches existing plugin status).

| field | type |
| --- | --- |
| `state` | `AndroidVpnState` |
| `seq` | `u64` monotonic per process |
| `session_id` | `string \| null` |
| `message` | `string \| null` |
| `updated_at_ms` | `u64` Unix epoch ms |

Plugin snapshot `AndroidVpnStatus` may add `active_outbound` / `listening`. Missing `seq` / `session_id` / `updated_at_ms` deserialize as `0` / `null` / `0`.

## ACL

| plugin | commands | default permission |
| --- | --- | --- |
| `android-vpn` | `registerListener`, `removeListener` | `android-vpn:default` |
| `android-settings` | `registerListener`, `removeListener` | `android-settings:default` |

`capabilities/mobile.json` (platforms `["android"]`) grants both defaults.

Rust constants: `ANDROID_VPN_PLUGIN_NAME`, `ANDROID_VPN_PERMISSION_DEFAULT`, `ANDROID_SETTINGS_PLUGIN_NAME`, `ANDROID_SETTINGS_PERMISSION_DEFAULT`, `ANDROID_INLINE_PLUGIN_COMMANDS`.

## Metrics

- Sampler is started by the service on CONNECTED and stopped on leaving CONNECTED / STOP / ERROR / DESTROY; the plugin never drives it.
- Metrics `session_id` is a UUID generated per user START and preserved across RECONNECT.
- Sampler ticks carry a generation token; stop bumps it and awaits the in-flight tick before `VpnMetricsStore.reset()`. Samples whose session mismatches are dropped.
- `getVpnMetrics` resolves `{ latest, samples }` (`samples` = ring, oldest first) so the UI can seed history.
- Metrics session UUID is persisted (`metrics_session_id`) so a sticky restart keeps it; cleared on user STOP.
- Rust: `get_android_vpn_metrics` decodes `{ latest, samples }` and returns `latest` (`RuntimeMetricsSnapshot`). New command `get_android_vpn_metrics_history() -> AndroidVpnMetricsSample[]` returns `samples` with `session_id` + `seq` intact.

## Android settings plugin (`openSettings`) result

`OpenSettingsResult { opened, fallback_used }` is unchanged. `opened` ∈ `app_notifications | app_details | battery_request | vpn_settings | system_settings | none`.

- `none` is returned only by `request_notifications_permission`: below API 33 (no runtime permission) or after permanent denial / user denial of the dialog. The UI then calls `openSettings("app_notifications")`.
- `vpn_settings` tries `android.settings.VPN_SETTINGS` first, then legacy `android.net.vpn.SETTINGS` (`fallback_used=true`), then app details / system settings.
- Hardware Back: Android always evaluates `window.__fractureBack()` first (callback re-registered on top of the `OnBackPressedDispatcher`); only on `"unhandled"` does it use webview history, else `moveTaskToBack`. Logcat tag `FractureBack`.
