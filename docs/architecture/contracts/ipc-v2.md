# IPC v2 contracts

Scope: IPC wire contract between tray app and service.

Wire tags stay `command` / `response` with `rename_all = "snake_case"`.
Types live in `crates/proxy-core`. TypeScript is generated into
`apps/fracture-multiplatform/src/types/generated/` via `ts-rs`
(`cargo test -p proxy-core --features ts ts_export`).

## ConnectionMode

`"proxy" | "tunnel"`

Default for missing `AppConfig.connection_mode`: `"proxy"`.
Android runtime views reuse the same enum and always report `"tunnel"`.

## TunnelSettings (`AppConfig.tunnel`)

| field | type | default |
| --- | --- | --- |
| `mtu` | `u16` | `1500` |
| `ipv6` | `bool` | `false` |
| `dns_servers` | `string[]` | `["1.1.1.1","8.8.8.8"]` |
| `interface_name` | `string \| null` | `null` (macOS must be `utunN` when set) |
| `bypass_cidrs` | `string[]` | RFC1918 + link-local (`10/8`, `172.16/12`, `192.168/16`, `169.254/16`); empty at plan time uses the same defaults |

v1 config files without these fields load unchanged.

## TunnelStatus (`StatusSnapshot.tunnel`)

| field | type |
| --- | --- |
| `interface` | `string \| null` |
| `routes_applied` | `bool` |
| `dns_overridden` | `bool` |
| `physical_interface` | `string \| null` |
| `last_error` | `string \| null` |

Absent (`null`) until a tunnel is applied. Tunnel apply is not part of this contract version.

## IpcErrorKind

`"unauthorized" | "invalid_input" | "not_found" | "unsupported" | "service_busy" | "os_adapter" | "engine" | "subscription" | "io" | "internal"`

`ProxyError` is constructed with an explicit kind at the call site (`ProxyError::new(kind, code, message)`). Mapping: validation → `invalid_input`, missing profile/subscription/config → `not_found`, auth → `unauthorized`, unsupported mode/profile → `unsupported`, engine/IO/internal faults → `internal` (or `engine` / `io` / `os_adapter` when that layer is known).

UI matches on `kind`, never on message text.

## IpcCommand additions

```json
{ "command": "connect", "mode": "proxy" }
{ "command": "connect", "mode": "tunnel" }
{ "command": "connect" }
{ "command": "disconnect" }
```

`mode` is optional. `enable_proxy` / `disable_proxy` stay as deprecated aliases:

| incoming | service mapping |
| --- | --- |
| `enable_proxy` | same path as `connect { mode: proxy }` |
| `connect` / `connect { mode: proxy }` | existing enable path |
| `connect { mode: tunnel }` | `error { kind: unsupported }` until tunnel mode lands |
| `disable_proxy` / `disconnect` | existing disable path |

## StatusSnapshot additions

| field | type | notes |
| --- | --- | --- |
| `mode` | `ConnectionMode` | from persisted `AppConfig.connection_mode` |
| `tunnel` | `TunnelStatus \| null` | `null` until tunnel mode lands |
| `seq` | `u64` | monotonic per service process (`AtomicU64`) |
| `generated_at_ms` | `u64` | Unix epoch milliseconds |
| `boot_id` | `string` | random UUID v4, new value every service process |

Clients **must reset `seq` tracking when `boot_id` changes** (service restart). Do not compare `seq` across different `boot_id` values.

Legacy snapshots without these fields deserialize as `mode=proxy`, `tunnel=null`, `seq=0`, `generated_at_ms=0`, `boot_id=""`.

TypeScript is generated from Rust (`#[ts(optional)]` / `#[ts(type = "number")]`). CI fails if `cargo test -p proxy-core --features ts` rewrites `apps/fracture-multiplatform/src/types/generated`.

## IpcResponse::Error

Current wire (this release):

```json
{
  "response": "error",
  "kind": "unsupported",
  "message": "Tunnel mode is not implemented yet",
  "error": {
    "kind": "unsupported",
    "code": "ipc.unsupported",
    "user_message": "Tunnel mode is not implemented yet"
  }
}
```

Canonical shape is `{ kind, message }`. Nested `error` (`ProxyError`) is kept for one release so existing tray/service match sites keep compiling.

Legacy frames still deserialize:

```json
{ "response": "error", "message": "legacy frame" }
{ "response": "error", "error": { "code": "service.unavailable", "user_message": "Service is not running" } }
```

Missing `kind` defaults to `"internal"`.

## AppConfig additions

```json
{
  "connection_mode": "proxy",
  "tunnel": {
    "mtu": 1500,
    "ipv6": false,
    "dns_servers": ["1.1.1.1", "8.8.8.8"],
    "bypass_cidrs": []
  }
}
```

Both fields are `#[serde(default)]`.

## Tunnel route snapshot (internal, `proxy-os`)

Persisted by the privileged service at
`proxy_ipc::default_tunnel_snapshot_path()` (`<state-dir>/tunnel-snapshot.json`).
Not an IPC frame. Schema version `2`.

| field | type | notes |
| --- | --- | --- |
| `version` | `u32` | `2` |
| `state` | `"applying" \| "applied"` | written `applying` **before** first OS mutation |
| `physical` | `{ interface, gateway_v4?, gateway_v6? }` | non-tun default (lowest metric) |
| `added_routes[]` | route entries | `preexisting: bool` — restore skips these |
| `added_routes[].blackhole` | `bool` | IPv6 leak block when `TunnelSettings.ipv6=false` |
| `dns` | tagged snapshot | Linux `LinuxResolvConf.path` is diagnostic only; restore always writes the adapter's `/etc/resolv.conf` (refuse symlink targets outside `/run` or `/etc`) |
| `added_routes[].step` | `"pending" \| "done"` | `pending` is persisted BEFORE the OS mutation (default `done` for old files) |
| `plan` | `TunnelRoutePlan?` | plan applied; a differing plan on reapply restores this snapshot first |
| `created_at_ms` | `u64` | |

`ipv6=false` on an IPv6-capable host blackholes `::/1` and `8000::/1`: macOS `route add -inet6 -net <dst> ::1 -reject` (fail fast), Linux `ip -6 route add blackhole`, **Windows: routes on `Loopback Pseudo-Interface 1`** (alias resolved via `ConvertInterfaceAliasToLuid`, on-link, no next hop). No route entry with `interface: None` reaches the Win32 layer (`InvalidInput`). No IPv6 default leak.

### Route transaction semantics

Per planned route: `query_route` (exact prefix) → same gateway+interface ⇒ `preexisting=true`, no mutation; different ⇒ `OsProxyError::RouteConflict { destination, existing }` and rollback → otherwise record `pending` + persist → mutate (EEXIST re-queried the same way) → mark `done` + persist. A save failure after a mutation rolls that mutation back. Restoring a `pending` step deletes only if `preexisting=false` AND the live route still matches what we would have added.

Errors (mapped to `IpcErrorKind` by the service): `RouteConflict` → `os.route_conflict`, `InvalidInput` → `os.invalid_input`, `RouteLeftover { leftover, dns_pending }` → restore/rollback incomplete; the snapshot file is rewritten with ONLY the leftover steps, so the next restore/apply retries just those. Interface names must match `^[A-Za-z0-9._-]{1,32}$` and not start with `-`. Reapply with an `applied` snapshot and a changed plan restores the old snapshot first.

Windows default-route choice: route metric + interface metric (`GetIpInterfaceEntry`), tie → lowest interface index. Windows DNS restore checks interface existence first (`ConvertInterfaceAliasToLuid` unknown alias → NotFound); netsh spawn failure on restore is fail-loud. Command-failure classification reads stdout+stderr. Linux resolv.conf: canonical target under `/etc|/run`, root-owned, atomic tmp+rename in the target dir.

File mode `0600` (Windows: inherit SYSTEM/Administrators ACL from the service state dir). Atomic write: tmp + fsync + rename.
