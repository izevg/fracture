# Дерево поставки

Первый блок — реальные tracked-файлы архитектуры. Второй — предложенные **новые исходные** пути для реализации принятых интерфейсов. Родительские каталоги с существующим кодом дополняются подпакетами. Фигурные скобки перечисляют отдельные файлы в одном каталоге. Содержимое существующих директорий и изменения текущих точек входа во второй блок не включены.

```text
docs/architecture/wl-bypass/
  README.md
  integration.md
  introspection.md
  vps.md
  contract/
    manifest.md
    runtime.md
    tree.md
```

```text
crates/proxy-core/src/relay/{mod.rs,manifest.rs,profile.rs,plan.rs}
crates/proxy-core/src/relay/wire/{mod.rs,vk.rs,telemost.rs}
crates/proxy-core/tests/relay/{main.rs,manifest.rs,profile.rs,plan.rs}
crates/proxy-service/src/relay/{mod.rs,lease.rs,sidecar.rs,cache.rs}
crates/proxy-service/tests/relay/{main.rs,discovery.rs,lifecycle.rs,egress.rs}
apps/fracture-multiplatform/tauri/mobile/relay/{mod.rs,adapter.rs,cache.rs}
apps/fracture-multiplatform/gen/android/app/src/main/java/io/fracture/client/vpn/relay/
  {RelaySession.kt,PhysicalNetwork.kt}
apps/fracture-multiplatform/gen/android/app/src/test/java/io/fracture/client/vpn/relay/
  {RelaySessionTest.kt,PhysicalNetworkTest.kt}

adapters/relay/{go.mod,go.sum}
adapters/relay/mobile/{mobile.go,mobile_test.go}
adapters/relay/internal/session/{session.go,network.go,events.go,session_test.go}
adapters/relay/internal/vk/{client.go,client_test.go}
adapters/relay/internal/telemost/{joiner.go,creator.go,stream.go,stream_test.go}
adapters/relay/cmd/fracture-relay/{main.go,control.go}
adapters/relay/cmd/fracture-telemost-creator/main.go
build/relay/{build.sh,manifest.sh}
build/relay/pins/{turnable.txt,telemost.txt,mobile.txt}
build/relay/patches/{turnable-listener.patch,turnable-network.patch,telemost-stream.patch}
build/relay/android/{go.mod,go.sum,bind.go}

crates/relay-publisher/Cargo.toml
crates/relay-publisher/src/{main.rs,discovery.rs,authority.rs,inventory.rs}
crates/relay-publisher/tests/discovery/{main.rs,auth.rs,mapping.rs}
deploy/relay/systemd/{fracture-relay@.service,fracture-relay-publisher.service}
deploy/relay/systemd/fracture-relay@vk.service.d/exec.conf
deploy/relay/systemd/fracture-relay@telemost.service.d/exec.conf
deploy/relay/ingress/{discovery.conf,publisher.conf}
deploy/relay/runbook/{canary.md,rollback.md}
```

**Изменения существующих файлов.** Core подключает `relay` в lib.rs, передаёт выбранный outbound в config и probe_config и расширяет существующие config/status. Desktop интегрирует subscription/fetch и apply, ServiceActor enable/teardown и стратегии system_proxy/tunnel; настройки установки и staging принадлежат macOS. Android меняет штатный subscription/orchestrator и VpnServiceLifecycle. Только ответственный за Go меняет AAR pipeline. Издатель согласует добавление workspace member и Cargo.lock с исполнителем core. Новые типы TS генерируются штатным процессом. Новых UI-экранов для первого сквозного теста не требуется. Временные work copies, AAR, patched upstream, binaries, credentials, билеты и manifests подписчиков остаются вне Git. Контрактами между исполнителями служат fixture, control v1, публичный API AAR и схема манифеста. [Распределение ответственности](runtime.md)
