# Встройка в Fracture

## C3. Владельцы компонентов

```mermaid
flowchart TB
  UI[UI] -->|запрос подключения| Owner[ServiceActor / Android lifecycle]
  Owner --> Planner[proxy-core: план путей]
  Owner --> Adapter[Runtime: адаптер конкретного протокола]
  Adapter -->|готовая сессия и порт| Owner
  Owner --> Builder[proxy-core: построение outbound]
  Builder --> Probe[probe core и proxy-probe]
  Probe -->|измерения| Verdict[proxy-core: вердикт]
  Verdict --> Owner
  Owner --> Engine[Сессионный Xray]
  Owner --> OS[OS proxy / TunnelRouteAdapter / VpnService]
  Owner -->|снимок статуса| UI
```

| Точка в существующем коде | Ответственность при расширении |
|---|---|
| [Парсер VLESS](../../../crates/proxy-core/src/protocol/vless.rs) и [импорт panel JSON](../../../crates/proxy-core/src/protocol/subscription_body/panel_json.rs) | Определить транспорт, security и число endpoint. Считать ограничения из исходного профиля до нормализации panel JSON, которая переносит только известные поля. При неизвестном override адреса, отдельном XHTTP downloadSettings, proxy chain или явной привязке интерфейса вернуть relay-ineligible с причиной. Direct обрабатывается по прежним правилам |
| [Идентичность](../../../crates/proxy-core/src/xray/connect/overlay.rs), [настройки](../../../crates/proxy-core/src/config/model.rs) | Привязку хранить в отдельном Fracture-профиле транспорта. Клиент получает привязку при обновлении URL-подписки. Заголовки ответа читают [desktop-загрузчик](../../../crates/proxy-service/src/subscription/fetch.rs) и [Android-загрузчик](../../../apps/fracture-multiplatform/tauri/mobile/subscription.rs), манифест разбирает общий код в proxy-core. Ключ — исходный ProfileIdentity, дополненный ревизией привязки и отпечатком эффективных настроек. Смена ключа REALITY, порта, XHTTP host/mode либо peer инвалидирует результат проверки. Секреты хранятся по ссылке на защищённое хранилище |
| [Сборщик сессии](../../../crates/proxy-core/src/xray/config/mod.rs) и [сборщик probe](../../../crates/proxy-core/src/xray/connect/plan/probe_config.rs) | Вызывают одну чистую функцию применения пути после разбора исходного outbound и вычисления SNI/Host, перед привязкой физического интерфейса. Для relay меняются только address/port единственного vnext. Golden-тест сравнивает весь остальной JSON, включая uuid, flow, настройки REALITY и XHTTP. Для relay закрепить выбранный outbound и исключить балансировку на другие серверы, в том числе при проверке egress |
| [Оркестратор desktop](../../../crates/proxy-service/src/connect/orchestrator.rs) и [ServiceActor](../../../crates/proxy-service/src/actor/engine_ops/enable.rs) | Одна операция подключения владеет поколением, адаптером, проверочным и рабочим Xray. Длительные операции идут вне акторного цикла. Завершение передаётся обратно актору, который сверяет поколение и публикует watch snapshot. Победивший мост остаётся жив при переходе с проверочного на рабочий Xray |
| [Привязка outbound](../../../crates/proxy-core/src/xray/config/inbounds.rs) и [план маршрутов](../../../crates/proxy-service/src/strategy/tunnel.rs) | Для локального dial убрать автоматический sockopt.interface и в probe, и в рабочей конфигурации. Для сокетов клиента relay выбрать физическую сеть, включая DNS, установление и обновление сессии. Сейчас стратегия получает server_ips через resolve_server_ips(links). Для relay передавать фактические внешние endpoint из адаптера, учитывать IPv4/IPv6 и смену адреса. Изменения маршрутов выполнять через существующий snapshot/apply/restore. В mixed исключить использование собственного системного прокси в bootstrap адаптера |
| [Android orchestration](../../../apps/fracture-multiplatform/tauri/mobile/connect/orchestrator.rs), [XraySessionSpec](../../../crates/proxy-core/src/config/mobile.rs), [VpnServiceLifecycle](../../../apps/fracture-multiplatform/gen/android/app/src/main/java/io/fracture/client/vpn/VpnServiceLifecycle.kt) | Двухфазный вызов с sessionId. После разрешения VPN Kotlin на lifecycle executor поднимает адаптер и возвращает Rust фактический порт. Rust формирует probe, preflight и session JSON. Kotlin запускает libXray и закрывает адаптер при revoke/stop. Для всех внешних сокетов, включая DNS и reconnect, предоставить адаптеру physical Network и protect(fd) до connect. Событие смены Network инвалидирует план. Сохранить существующий порядок startForeground и stopSelfResult |
| [Снимок состояния](../../../crates/proxy-core/src/state/status.rs), [IPC UI](../../../apps/fracture-multiplatform/src/shared/ipc/tauri.ts) | Расширение статуса аддитивное. TS генерируется из Rust, UI выводит фактически проверенный путь, фазу и тип ошибки. IPC принимает идентификатор настроенной привязки. Исполняемый файл и аргументы сервиса выбирает runtime из поставки |

## C4. Контракты на уровне кода

Контракт нижнего уровня разделяет выбор пути и подготовку сети. Rust использует выбранный пользователем профиль. Для прямого подключения действует штатная политика панели. Переход на relay требует однозначного соответствия конкретному узлу. Для пула с несколькими возможными узлами пользователь сначала выбирает профиль. В публичном запросе подключения `allow_relay_fallback` отсутствует или равен `false` для прямого подключения. Значение `true` разрешает планировщику подключить relay после сбоя прямого пути. Старые IPC-запросы без поля сохраняют прямой маршрут.

### Согласие на обход блокировок

На macOS и Android основная кнопка подключения сохраняет прежнее действие. Отдельный переключатель «Обход блокировок» по умолчанию выключен. На macOS он доступен в режиме «Прокси». Каждая попытка начинается с прямого подключения. Владелец сессии фиксирует согласие при старте попытки. При включённом переключателе сетевой отказ прямого пути или неуспешная проверка выхода в интернет разрешает переход на запасной путь. Настройку можно изменить перед подключением и после отключения. Обнаружение доступных привязок выполняется независимо от согласия.

Если согласие выключено, UI показывает предложение «Не можем установить соединение. Попробовать обойти блокировки?» только по типизированному результату актуальной прямой попытки, указывающему на сетевой отказ или отказ проверки выхода в интернет. Отмена, смена режима, профиля или сети снимает предложение. Перед обработкой нажатия владелец сверяет поколение попытки, режим, профиль и сетевую эпоху. Принятие актуального предложения включает переключатель и сразу запускает новую попытку с зафиксированным согласием. Закрытие предложения сохраняет Direct.

IPC macOS ждёт до 45 секунд для Direct и добавляет до 75 секунд при явном согласии на relay. На Android, если прямые пробы исчерпаны, явный отказ от обхода даёт `connect_probe_exhausted`. При согласии и отсутствии проверенного relay Android возвращает `egress_unreachable` до запуска VPN. Запрос без поля продолжает прежний сценарий Direct.

При активной передаче клиент и гостевой creator Telemost отправляют по одному кадру VP8 за такт с интервалом 1/24 секунды. Потоки Xray внутри носителя остаются под защитой mTLS. Кадры данных Fracture используют ограничение очереди KCP. Закрытие потока или истечение дедлайна прерывает запись, ожидающую освобождения окна. Формат кадров сохраняется.

Проверки HTTPS через Telemost идут последовательно и ждут до 24 секунд на запрос. На macOS один кандидат Telemost получает до 65 секунд в пределах общего бюджета relay. На Android проверка до запуска TUN и проверка после запуска имеют отдельный бюджет до 45 секунд. Бюджет после запуска приходит из Rust в спецификации сессии.

На macOS при регистрации через SMAppService сервис запускает `fracture-relay` из `Contents/Resources`. Установщик LaunchDaemon проверяет relay в пакете и устанавливает копию с владельцем `root:wheel` в `/Library/PrivilegedHelperTools/io.fracture.relay` до остановки работающего сервиса. LaunchDaemon использует этот фиксированный путь.

```text
TransportPolicy = Direct | Auto | Require(binding_id)
plan_paths(original_profile, verified_manifest?, policy, build_capabilities,
           network_epoch, now, last_success?) -> PathPlan | PlanError
PathPlan = { original_identity, outbound_digest, node_id?, network_epoch,
             policy, ordered_candidates: [Direct | Relay(binding_id, revision)] }
prepare(candidate, generation, network_epoch, deadline, cancel)
    -> LeaseId | RelayError
events(lease) -> Ready(generation, network_epoch, lease, loopback_port, endpoints)
               | Failed(error_kind, phase) | Lost(error_kind, phase)
apply_path(original_outbound, plan, ready_lease) -> EffectiveOutbound | PlanError
stop(lease) -> ()   // идемпотентно
```

PlanError различает missing_binding, ambiguous_profile, incompatible_profile, unsupported_build, expired и revoked. RelayError различает cancelled, bootstrap_unavailable, peer_auth_failed, network_changed, transport_failed, budget_exhausted и egress_unverified. Владельцу UI выдаётся typed kind, phase и длительность. Go получает только параметры выбранного binding и возвращает результат внешнего соединения. Rust сверяет generation/epoch, lease и revision до каждой смены состояния. Строковый идентификатор разрешается внутри проверенного кэша. Одна и та же копия EffectiveOutbound питает probe и рабочую сессию. Для relay подстановка меняет только адрес и порт vnext[0]; автоматически добавляемый sockopt.interface применяется к прямому dial. Явная исходная привязка интерфейса исключает relay. Golden тест нормализует tag и сравнивает весь оставшийся JSON. Маршрут проверки и пользовательский catch-all ссылаются на выбранный тег; существующие локальные bypass/block правила остаются в силе. [Типы манифеста](contract/manifest.md) · [Sidecar и gomobile](contract/runtime.md)

Пара **provider + wire_version** выбирает согласованный клиент и сервер. Для VK первый адаптер оборачивает Turnable v0.8.7 в режиме relay. Клиент открывает TCP listener на loopback для одного route ID, сервер связывает этот ID с одним адресом Xray. Типизированное событие Ready должно содержать порт, реально назначенный после bind. Для проверки готовности адаптера требуется открытие пробного потока по маршруту. [Клиентский CLI](https://github.com/TheAirBlow/Turnable/blob/v0.8.7/cmd/client.go) · [Маршруты сервера](https://github.com/TheAirBlow/Turnable/blob/v0.8.7/docs/server/CONFIG.md)

У Telemost v0.5.2 штатный joiner поднимает SOCKS5. Для утверждённого wire v1 адаптер принимает TCP на loopback и открывает фиксированный тип потока к creator. Creator проверяет mTLS и разрешение клиента до подключения к единственному адресу своего Xray. Пакет с обычным SOCKS CONNECT произвольного назначения отклоняется. Готовность Telemost требует реализации этого контракта на обеих сторонах и отдельного сквозного теста. [Границы upstream и обязательные проверки](contract/runtime.md)

На desktop предлагается упакованный дочерний процесс с локальным каналом управления, на Android — библиотека с тем же контрактом. Готовность, передача порта, события и отмена требуют обёртки над исходным транспортом. Разбор текста stderr для синхронизации не подходит. Клиентский порт занят с момента bind до закрытия lease. При отмене экземпляр закрывает потоки, listener и внешний transport. При Disconnect, падении Xray и рестарте сервиса владелец освобождает ресурсы, восстанавливает OS-снимок и удаляет временный конфиг. Сохранённая подписка никогда не содержит эфемерный порт. На старте сервис отбрасывает конфиг с завершённым lease и генерирует новый даже при прежнем номере порта.

Первый срез допускает один outbound VLESS с единственным endpoint и пользователем, REALITY и XHTTP stream-up с общим TCP-направлением. Обычный VLESS/TCP получает отдельную capability после проверки. Профиль, который зависит от отличий вендорской сборки Xray (например, специфического fingerprint), требует совместимого core также при прямом подключении.

### Восстановление окна Telemost KCP

Новый процесс приложения начинает KCP с нулевых номеров пакетов. Живой creator мог уже обработать эти номера в предыдущей сессии. При подготовке адаптер посылает обычную конфигурацию по KCP и отдельно запрашивает восстановление по неупорядоченному каналу той же дорожки VP8. Свежий creator и прежняя версия creator могут подтвердить обычную конфигурацию. Новый creator отвечает на запрос восстановления после того, как на этой дорожке успешно проверил сертификат клиента и его допуск по mTLS.

Клиент сверяет подпись challenge с сохранённым отпечатком SPKI creator и подписывает пару одноразовых значений своим уже разрешённым ключом. Подписи также покрывают отпечатки обоих участников. Creator закрывает старые потоки и подтверждает установку нового окна подписанным ответом. При повторной доставке того же доказательства creator в пределах срока его действия отправляет то же подтверждение. После проверки ответа клиент устанавливает то же окно и ждёт подтверждения новой конфигурации перед публикацией loopback-порта. Каждый новый поток проходит mTLS перед подключением к Xray. [Обмен и подготовка](../../../adapters/relay/telemost/recovery)

Данные KCP передаются с медиадорожки в ограниченную очередь до подтверждения KCP. Если очередь заполнена, отправитель повторяет передачу по правилам KCP, а дорожка продолжает принимать управляющие кадры. [Патч транспорта](../../../build/relay/patches/whitelist-bypass-v0.5.2.patch)

### Вызовы при переходе на запасной путь после согласия

```mermaid
sequenceDiagram
  participant A as Владелец сессии
  participant R as RelayAdapter
  participant B as Сборщик proxy-core
  participant P as Проверочный Xray
  participant X as Рабочий Xray
  A->>R: prepare(binding, network, generation)
  R-->>A: Ready(lease, port, endpoints)
  A->>B: apply_path(outbound, identity, lease)
  B-->>A: effective_outbound
  A->>P: build_probe_config и probe через effective_outbound
  P-->>A: CandidateResult
  A->>P: stop
  alt PASS и поколение актуально
    A->>X: Запуск с тем же effective_outbound и lease
    X-->>A: Результат проверки рабочей сессии
  else Отказ или отмена
    A->>R: stop(lease)
  end
```

В desktop-сборщике естественная точка подстановки — после формирования и настройки выбранного outbound в build_xray_config_with_server_auto и до bind_outbounds_to_interface. В проверочном сборщике — внутри build_probe_config для копии кандидата до bind_interface_if_absent. В обоих местах передаётся один PreparedRelay. Сборщики принимают только проверенный loopback endpoint, I/O остаётся у владельца lease. Если запуск рабочего Xray или его проверка завершаются ошибкой, владелец останавливает оба runtime и выполняет rollback стратегии.
