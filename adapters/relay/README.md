# Fracture Relay Adapters (`fracture.local/relay`)

Go transport and packaging layer for Fracture's relay bindings (`vk_turn` and `telemost_sfu`), targeting:
1. **Desktop sidecar** (`cmd/fracture-relay`) — Darwin / Linux / Windows stdin/stdout JSON-line control v1 binary.
2. **Android mobile bridge** (`mobile`) — `gobind` package combined with `libXray` into a single `libXray.aar` (`build/xray/android/build-aar.sh`).
3. **VPS Telemost creator** (`cmd/telemost-creator`) — fixed-loopback-backend mTLS/ACL creator service.

## Control v1 JSON Pipe (`fracture-relay`)

One UTF-8 JSON object per line on stdin/stdout, max frame size `1 MiB`. No config/credentials via CLI flags or environment variables; HTTP/SOCKS proxies are explicitly disabled (`Proxy: nil`).

### Stdin commands
- `{"op":"hello"}` -> `{"version":1,"kind":"hello","providers":["vk_turn","telemost_sfu"],"wires":[1]}`
- `{"op":"prepare","request":{...}}` -> synchronously emits `{"version":1,"lease":<id>,"generation":<g>,"network_epoch":<e>,"kind":"accepted"}`, then serialized lifecycle events:
  - `preparing`
  - `endpoint_pending` (`endpoint_id`, `endpoint_ip`) when `require_endpoint_approval: true`
  - `ready` (`loopback_port`, `physical_endpoints`)
  - `failed` / `lost` (`error_kind`, `last_phase`, `reason`)
- `{"op":"endpoint_allowed","endpoint_id":"<id>"}` / `{"op":"endpoint_denied","endpoint_id":"<id>"}`
- `{"op":"stop","lease":<id>}` -> deterministic teardown, emits `stopped`.
- EOF on stdin deterministically stops all active leases and exits.

## Mobile `gobind` API (`mobile`)

```go
type NetworkHooks interface {
    ProtectAndBind(fd int64, networkEpoch int64) bool
    Resolve(host string, networkEpoch int64) (string, error) // JSON array of IP literals
}
type Events interface { OnEvent(message string) }
func Prepare(request string, hooks NetworkHooks, events Events) (int64, error)
func Stop(lease int64) error
```

All external TCP, unconnected UDP, HTTP, WebSocket, TURN, and ICE sockets enforce `ProtectAndBind` and `Resolve` prior to `connect`/`sendto`, failing closed if `ProtectAndBind` returns `false`.
