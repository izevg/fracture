# Сборка и границы реализации v1

Серверный адаптер передаёт поток в локальный вход Xray. Издатель работает на HTTPS-источнике подписки. Сервер подписки и узел с входом Xray могут различаться. Издатель публикует привязку только при однозначном сопоставлении профиля и доступного входа. [Приёмка узла](../vps.md)

### Передача между владельцами

| Владелец | Исходники и результат | Что получает следующий исполнитель |
|---|---|---|
| Общее ядро Rust | `crates/proxy-core`, генерируемые типы. Читает wire v1, проверяет исходный профиль, сохраняет явные SNI/Host и строит единый PathPlan | Валидированные параметры и упорядоченные кандидаты. Оба runtime вызывают те же функции |
| Адаптер Go и его сборка, один исполнитель | Весь `adapters/relay/`, `build/relay/`, изменения `build/xray/android/build-aar.sh`. Владеет upstream pins, необходимыми патчами, реализацией клиента для обеих ОС, серверный адаптер и всеми gomobile/go зависимостями | Один sidecar с control v1; один составной AAR с двумя Java API; Linux-бинарник фиксированного серверный адаптер после допуска |
| macOS | `crates/proxy-service`, `crates/proxy-os`, `scripts/release/stage/macos.sh`, Tauri bundle resources, installer. Запускает поставленный sidecar, владеет lease, probe и маршрутизацией | Сквозной результат через подписанный установленный bundle, восстановление после сбоя |
| Android | `apps/fracture-multiplatform/tauri/mobile/` и Kotlin под `gen/android`. Вызывает Java API, привязывает сокеты к физической Network, держит lifecycle и доверенное хранилище | Проверка собранного APK, live protect и reconnect. Все изменения состава AAR передаются владельцу Go |
| Издатель и эксплуатация VPS | `deploy/relay/` и `crates/relay-publisher/` с подключением crate к workspace. Издатель использует proxy-core для профилей и digest, получает актуальные права от действующего обработчика подписки. Оператор готовит ACL, конфиг, rollout и rollback | Same-origin discovery, персональный манифест, готовый фиксированный backend и контрольные запросы. Go-код серверный адаптер и общий go.mod поставляет владелец адаптера |
| UI | Публичный generated status из proxy-core и события IPC. Выбор Direct/Auto/Require по binding_id | Отображает путь после проверки, причину отказа и истечение. Не конструирует манифест или запуск процесса |

Первый GET по обычному пути подписки с заголовком discovery передаётся локальному издателю либо обрабатывается доверенным middleware владельца subscription ingress. Тот вызывает фиксированный private upstream панели, проверяет его результат, передаёт неизменённые байты подписки и только затем выдаёт билет. Предлагаемая точка второго GET — `/_fracture/v1/capabilities/<ticket>` на том же origin, с отключённой записью полного URI в журналы на всех прокси. В обработчике второго GET издатель повторно проверяет исходную подписку через разрешённый локальный origin или авторитетное хранилище прав. Билет привязан к источнику/субъекту/ревизии/хэшу и короткому TTL, ключ выдачи берётся из service credentials. Публичный handler не принимает путь к файлу, URL панели, node_id или адрес назначения. Для обычного GET действует штатный обработчик. Издатель на subscription-node может обслужить запись relay-node через заранее настроенный inventory с короткой арендой готовности. Оба оператора передают новые ревизии через доверенный канал управления; просроченная запись исключается.

### Единый клиент адаптера

Предлагаемый Go package `adapters/relay/mobile` экспортирует пригодные для gobind примитивы. Те же lower-level session и provider packages вызываются desktop sidecar. Одна операция обслуживает одно поколение. `request` — UTF-8 JSON из доверенного Rust builder: version=1, generation, network_epoch, binding_id, provider, wire_version, parameters и deadline_ms (оставшийся бюджет). Значения времени отсчитывает локальный runtime. Номер порта выбирает только владелец listener. В IPC приложения и публичном статусе parameters отсутствуют.

```go
type NetworkHooks interface {
    ProtectAndBind(fd int64, networkEpoch int64) bool
    Resolve(host string, networkEpoch int64) (string, error) // JSON array of IP literals
}
type Events interface { OnEvent(message string) }
func Prepare(request string, hooks NetworkHooks, events Events) (int64, error)
func Stop(lease int64) error
```

Prepare валидирует вход и возвращает положительный local lease ID до сетевой работы. Подписка на события устанавливается до запуска, потребитель буферизует раннее событие по lease/generation. Начальная фаза — preparing. JSON-событие всегда содержит version, lease, generation, network_epoch, kind. Ready добавляет loopback_port и physical_endpoints после bind и установления внешнего маршрута. Failed/Lost добавляют ограниченный error_kind и последнюю подтверждённую фазу. Stop закрывает listener, активные streams и transport, отменяет DNS/handshake, дожидается окончания работы в пределах deadline и допускает повторный вызов. Успешный Ready запускает probe. Только прошедший egress lease может стать active. Смена сети или истечение прав инвалидируют lease даже после Ready.

На macOS sidecar получает один prepare envelope и затем stop по унаследованным stdin/stdout pipes (UTF-8 JSON по одному событию на строку, лимит кадра 1 MiB). Первый ответ Accepted содержит lease, затем Ready/Failed; порядок записи на pipe сериализован. Есть операция Hello с ответом version, providers и wires. EOF на любом владельческом канале останавливает операцию. Родитель завершает и reap-ит зависший child после deadline. Stderr содержит только отфильтрованные фазы. Runtime определяет абсолютный executable из root-owned install/bundle; конфиг и credentials идут по pipe. Аргументы CLI, переменные окружения с proxy и разбор stdout upstream исключены из control v1.

### Внешние сокеты и маршруты

* **macOS mixed.** До изменения системного proxy определить физический интерфейс, resolver и сеть. Go использует собственный transport с отключённым HTTP/SOCKS proxy для bootstrap, DNS и reconnect. Loopback Xray → relay остаётся локальным. Проверка рабочего Xray предшествует применению системного proxy.
* **macOS TUN.** Снимок physical gateway и ifindex принадлежит Rust. Go привязывает каждый внешний IPv4/IPv6 socket до первого send/connect к этому ifindex, включая resolver и новые потоки. До захвата default route runtime добавляет исключения только для фактических внешних IP в текущий TunnelRoutePlan. Для нового назначения sidecar сообщает `endpoint_pending(id, ip)` до первого пакета и ждёт `endpoint_allowed(id)` от владельца snapshot/apply. Ошибка или смена default network отменяет поколение; старые host routes удаляются после закрытия потоков. При отсутствии pre-dial контроля для одного из путей TUN для данной сборки остаётся direct. Проверяются маршруты до и после TUN и восстановление исходных DNS/маршрутов при SIGTERM и следующем старте.
* **Android VPN.** Выбрать underlying Network с INTERNET и NOT_VPN. Resolve использует эту Network. Go вызывает ProtectAndBind через pre-connect hook на всех внешних TCP/UDP fd, включая unconnected UDP до первого sendto, сигнальные соединения, DNS и reconnect. Kotlin сверяет epoch, вызывает VpnService.protect(fd) и Network.bindSocket(FileDescriptor) на ещё не подключённом сокете. Временный ParcelFileDescriptor создаётся дублированием и закрывается после bind; оригинальным fd владеет Go. Любой false/exception закрывает сокет до отправки. `setUnderlyingNetworks` указывает сеть системе. Bound Network и protect должны действовать для **каждой** транспортной библиотеки. Адаптер без такой инъекции исключается из Android build capabilities. [VpnService](https://developer.android.com/reference/android/net/VpnService#protect(int)) · [Network.bindSocket](https://developer.android.com/reference/android/net/Network#bindSocket(java.io.FileDescriptor))
* **Android lifecycle.** После разрешения VPN Rust передаёт типизированный запрос с session_id. Kotlin выполняет startForeground, запускает Prepare на lifecycle executor, возвращает Ready в Rust. Rust формирует probe и рабочий XraySessionSpec с тем же портом и session_id. Preflight тестирует JSON без TUN. После establish и запуска libXray проверяется egress. Смена Network, onRevoke и stop отменяют поколение, закрывают Xray, adapter и TUN, завершают соответствующий startId. Старое Ready только освобождает свой lease.

Для Android libXray — singleton процесса. Проверочный Xray полностью останавливается до запуска рабочего экземпляра, адаптер сохраняет lease. Тест регистрирует protect/bind для новых fd отдельно от прежних после переключения Wi-Fi → cellular, удерживает сеть при смене default и проверяет остановку при отказе protect. Для macOS проверяются параллельные XHTTP-потоки, отмена во время bootstrap и падение дочернего процесса между probe и активацией proxy. [Ограничение libXray](../../../../apps/fracture-multiplatform/gen/android/app/src/main/java/io/fracture/client/xray/XrayRuntimeSupport.kt)

### Поставляемые артефакты

| Цель | Состав и условие включения |
|---|---|
| macOS arm64 mixed | Sidecar для того же target triple, root-owned установка рядом со штатным сервисом/Xray, SHA-256 в manifest. Staging, подпись вложенного Mach-O, затем подпись и проверка всего app bundle. Проверка из установленного приложения на чистой машине. На x64 включать только после отдельной сборки и такой же проверки |
| macOS TUN | Тот же binary и отдельный gate pre-dial + post-route egress. Один успешный mixed не включает TUN |
| Android API 28+, release matrix android-universal | Одна сборка gomobile bind с пакетами libXray и relay/mobile, один AAR под прежним именем libXray.aar и единый libgojni.so для каждой ABI APK. Существующие вызовы libXray.LibXray и новый Java API mobile.Mobile компилируются и загружаются одновременно. Проверить финальные classes.jar/DEX и JNI dirs, cold start на arm64, ещё одной заявленной ABI и live физическом устройстве. ABI без проверки исключается из заявленной матрицы relay |
| Linux на VPS | Адаптер для нужной архитектуры, контрольные суммы и отдельная служба. Адаптер ограничивает потоки разрешённым входом Xray. |
| Windows, Linux desktop и иные платформы | Клиент использует доступные в сборке пути. При отсутствии поддержки сигнальных каналов остаётся прямое соединение. |

Владельцу Go: собирать в копии libXray под target, сохранить существующий replace Xray-core. Добавить локальный Go module адаптера через require/replace только в этой копии и один раз вызвать gomobile bind для обоих import path с API, совместимым с minSdk 28, и текущим флагом выравнивания 16 KiB. Согласовать Go, NDK, версию x/mobile/gobind и транзитивные Pion/crypto по единому module graph, проверить `go list -m all` и manifest исходников/ABI/хэшей. Gradle уже включает все libs/*.aar. Две независимо сгенерированные AAR с go.Seq/libgojni либо pickFirst маскируют конфликт и не проходят gate. При неразрешимой несовместимости поставляется штатный direct AAR. По base Go pin 1.26.2, CI использует NDK 27.2.12479018, compile/target SDK приложения 36. Фактическая upstream команда libXray v26.3.27 указывает -androidapi 21; Fracture устанавливает собственный minSdk 28. [Fracture AAR](../../../../build/xray/android/build-aar.sh) · [Upstream AndroidBuilder](https://github.com/XTLS/libXray/blob/v26.3.27/build/app/android.py) · [gomobile bind](https://pkg.go.dev/golang.org/x/mobile/cmd/gomobile)

### Проверка готовности

Сигнальный канал ICE требует действующих учётных данных, разрешённых для подключения к выбранному входу Xray. Для сигнального канала WebRTC оператор выдаёт привязку в подписке. Оба адаптера проверяют допуск и ограничивают назначение входом Xray из привязки.

Издатель объявляет канал после проверки на целевых платформах. Проверьте успешные независимые HTTPS-запросы и полную загрузку тестового файла через выбранный профиль при недоступном прямом соединении. При отмене или отзыве адаптер закрывает активные потоки. [Приёмка и откат](../vps.md)
