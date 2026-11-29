+++
title = "Как добавить discovery к подписке"
description = "Привяжите реле к подписке 3x-ui или Xray, настройте Nginx и проверьте оба запроса Fracture."
weight = 20
+++

Пользователю выдайте обычную HTTPS-ссылку подписки. В ответе оставьте стандартный список VLESS или поддерживаемый JSON Xray. Fracture добавляет к запросу `Fracture-Discovery: 1`, получает временный путь в заголовке `Fracture-Capabilities` и запрашивает конфигурацию реле на том же HTTPS-хосте. Обычный клиент Xray по этой ссылке по-прежнему получает исходную подписку.

```mermaid
sequenceDiagram
  participant C as Fracture
  participant N as Nginx HTTPS
  participant P as Publisher
  participant S as Подписка 3x-ui
  C->>N: GET подписки + Fracture-Discovery
  N->>P: Пересылает запрос на 127.0.0.1:18191
  P->>S: GET исходной подписки
  S-->>P: Байты подписки пользователя
  P-->>N: Те же байты + Fracture-Capabilities
  N-->>C: Подписка и временный путь
  C->>N: GET /_fracture/v1/capabilities/тикет
  N->>P: Пересылает запрос
  P->>S: Повторно проверяет доступность подписки
  P-->>N: Манифест с привязкой профиля к реле
  N-->>C: Манифест
```

## 1. Выберите подписку и профиль

В 3x-ui откройте **Inbounds**, добавьте отдельного тестового пользователя во входящий профиль VLESS/REALITY с транспортом **XHTTP stream-up** и скопируйте ссылку на его подписку. Для отдельного Xray разместите VLESS-ссылку пользователя одной строкой по закрытому HTTPS-пути подписки. Проверьте прямое подключение к этому профилю. Настройте [creator Телемоста и локальный inbound Xray]({{< relref "telemost" >}}) с тем же пользователем и параметрами XHTTP/REALITY.

В примере внешний адрес подписки — `https://subs.example.net/sub/REPLACE_SUBSCRIBER_TOKEN`, сервис подписок 3x-ui слушает `127.0.0.1:18080`, а HTTPS принимает Nginx. Подставьте свои путь и порт. Если в ссылке есть параметры после `?`, оставьте их в `target` в исходном виде. В `location` Nginx укажите только путь. Для каждого пользователя заведите отдельную ссылку и клиентский сертификат.

## 2. Получите отпечатки подписки и профиля

Соберите publisher из версии исходников с командой `--describe-subscription`. Выполняйте команды из локальной копии репозитория, доступной только вам. В `room.url` положите HTTPS-ссылку приглашения в комнату одной строкой, в `creator.crt` — публичный сертификат creator, в `client.crt` и `client.key` — сертификат и ключ тестового пользователя. Если их ещё нет, выполните [шаг с сертификатами]({{< relref "telemost" >}}).

```bash
cargo build --locked --release -p relay-publisher
```

Скачайте тело подписки в файл. Команда использует тот же парсер и правила отбора, что publisher, и выдаёт только хеши и идентификаторы. В этом примере ожидается один подходящий профиль. Если список пуст, сначала исправьте параметры профиля или его формат.

```bash
umask 077
origin='https://subs.example.net'
target='/sub/REPLACE_SUBSCRIBER_TOKEN'
revision=1

get_subscription() {
  printf 'url = "%s%s"\n' "$origin" "$target" |
    curl --config - --fail --silent --show-error \
      --header 'Accept-Encoding: identity' \
      --user-agent 'fracture-service/1.0' \
      --header 'Accept: application/json, text/plain;q=0.9, */*;q=0.1' "$@"
}

get_subscription --output subscription.body
./target/release/relay-publisher --describe-subscription subscription.body > fingerprints.json
jq -e '.profiles | length == 1' fingerprints.json
```

Хеш учитывает байты ответа, включая переносы строк и переносы внутри Base64. Если одну ссылку будут использовать и на компьютере, и на Android, сервер подписки должен отдавать обоим клиентам одинаковое тело без сжатия. Для отдельной проверки Android используйте `User-Agent: fracture-mobile/0.1` и `Accept: */*`. Если 3x-ui возвращает разные представления, настройте единый формат для этой ссылки или заведите отдельную ссылку с записью publisher для каждого формата.

## 3. Соберите и установите конфиг publisher

Команда ниже создаёт полный конфиг с одной привязкой. При обновлении увеличивайте `revision` относительно последней опубликованной ревизии пользователя. Срок действия записи и привязки должен совпадать и укладываться в 24 часа, срок действия комнаты и ключей. В примере привязка действует один час. Автозапуск службы срок действия не продлевает. Для постоянной эксплуатации запланируйте пересборку конфига и обновление ревизии до истечения записи. При просроченной записи подписка продолжит работать напрямую.

```bash
expires_at=$(( $(date +%s) + 3600 ))
openssl x509 -in creator.crt -pubkey -noout |
  openssl pkey -pubin -outform DER |
  openssl dgst -sha256 -r | cut -d ' ' -f 1 > creator.spki

printf '%s\n' "$target" > subscription.target
jq --arg host "${origin#https://}" \
   --argjson revision "$revision" --argjson expiry "$expires_at" \
   --rawfile target subscription.target --rawfile room room.url \
   --rawfile pin creator.spki --rawfile cert client.crt --rawfile key client.key '
  {
    listen: "127.0.0.1:18191", upstream: "127.0.0.1:18080",
    origin_host: $host, ticket_ttl_secs: 30,
    subscriptions: [{
      subscriber_id: "pilot", target: ($target | rtrimstr("\n")),
      revision: $revision, expires_at: $expiry, subscription_digest,
      profiles: [.profiles[0] + {
        node_id: "xray-pilot", transports: [{
          binding_id: "telemost-pilot", wire_version: 1, expires_at: $expiry,
          provider: "telemost_sfu", parameters: {
            room_uri: ($room | rtrimstr("\n")),
            creator_spki_sha256: ($pin | rtrimstr("\n")),
            client_cert_pem: $cert, client_key_pem: $key
          }
        }]
      }]
    }]
  }' fingerprints.json > config.json
```

Скопируйте на VPS собранный бинарник, конфиг и [unit publisher](https://github.com/izevg/fracture/blob/main/deploy/relay/systemd/fracture-relay-publisher.service). На VPS, из папки с этими файлами:

```bash
sudo install -D -m 0755 relay-publisher /usr/local/libexec/fracture/relay-publisher
sudo install -D -m 0600 config.json /etc/fracture/relay/publisher/config.json
sudo install -m 0644 fracture-relay-publisher.service /etc/systemd/system/
sudo sh -c 'umask 077; test -f /etc/fracture/relay/publisher/ticket-key ||
  openssl rand -out /etc/fracture/relay/publisher/ticket-key 32'
sudo systemctl daemon-reload
sudo systemctl start fracture-relay-publisher.service
sudo systemctl is-active fracture-relay-publisher.service
```

Publisher слушает loopback и читает конфиг при старте. После замены `config.json` перезапустите службу, чтобы она прочитала новую ревизию. Закройте доступ к ключу тикетов и конфигу. В конфиге находится ключ пользователя. Publisher выдаёт его после повторной проверки доступа к исходной подписке. Ссылка подписки даёт доступ к этому ключу, поэтому передавайте её только назначенному пользователю.

## 4. Настройте маршруты на HTTPS-хосте подписки

Добавьте `map` в секцию `http` Nginx, а остальные блоки — в существующий HTTPS `server` подписок. Если для выбранной ссылки уже есть точный `location`, добавьте условия в него. Остальные подписки продолжат идти по старым правилам. Отключите кэширование этих путей в CDN, если он используется.

```nginx
# nginx.conf: http { ... }
map $http_fracture_discovery $fracture_discovery {
    default 0;
    "1"     1;
}

# Existing HTTPS server { ... } for subs.example.net
location = /sub/REPLACE_SUBSCRIBER_TOKEN {
    access_log off;
    error_log /dev/null crit;
    proxy_cache off;
    gzip off;
    error_page 418 = @fracture_discovery;
    if ($fracture_discovery) { return 418; }
    proxy_pass http://127.0.0.1:18080;
    proxy_set_header Host $http_host;
    proxy_set_header X-Forwarded-Proto https;
    proxy_hide_header Fracture-Capabilities;
    proxy_ignore_headers X-Accel-Redirect;
}

location @fracture_discovery {
    access_log off;
    error_log /dev/null crit;
    proxy_cache off;
    gzip off;
    proxy_pass http://127.0.0.1:18191;
    proxy_set_header Host $http_host;
    proxy_ignore_headers X-Accel-Redirect;
}

location ^~ /_fracture/v1/capabilities/ {
    access_log off;
    error_log /dev/null crit;
    error_log /dev/null crit;
    proxy_cache off;
    gzip off;
    proxy_pass http://127.0.0.1:18191;
    proxy_set_header Host $http_host;
    proxy_ignore_headers X-Accel-Redirect;
}
```

Publisher передаёт путь и строку запроса целиком в сервис подписок на `18080`. Этот сервис должен принимать публичный заголовок Host и возвращать HTTP 200 с телом подписки. Оставьте его порт закрытым снаружи. Проверьте конфигурацию и перечитайте её через `sudo nginx -t && sudo systemctl reload nginx`. [Шаблон с обработкой недоступности publisher](https://github.com/izevg/fracture/tree/main/deploy/relay/ingress)

## 5. Проверьте подписку и discovery

В том же сеансе выполните команды с функцией `get_subscription` из шага 2. Второй URL запрашивайте сразу, в примере тикет действует 30 секунд. Проверка выводит логическое значение, а тела, заголовки и ключи остаются в локальных файлах с закрытым доступом.

```bash
get_subscription --dump-header legacy.headers --output legacy.body
get_subscription --header 'Fracture-Discovery: 1' \
  --dump-header discovery.headers --output discovery.body
cmp legacy.body discovery.body
if grep -qi '^Fracture-Capabilities:' legacy.headers; then
  printf '%s\n' 'unexpected discovery header on legacy request' >&2
  exit 1
fi

cap_path=$(awk 'tolower($1) == "fracture-capabilities:" {
  sub(/\r$/, "", $2); print $2
}' discovery.headers)
printf '%s\n' "$cap_path" | grep -Eq '^/_fracture/v1/capabilities/[a-f0-9]{64}$' || exit 1
printf 'url = "%s%s"\n' "$origin" "$cap_path" |
  curl --config - --fail --silent --show-error \
    --dump-header caps.headers --output caps.json
jq -e --slurpfile expected fingerprints.json '
  .schema_version == 1 and
  .subscription_digest == $expected[0].subscription_digest and
  .profiles[0].profile_identity == $expected[0].profiles[0].profile_identity and
  .profiles[0].outbound_digest == $expected[0].profiles[0].outbound_digest and
  .profiles[0].transports[0].provider == "telemost_sfu"
' caps.json
grep -qi '^Cache-Control:.*no-store' caps.headers
```

Импортируйте эту же HTTPS-ссылку во Fracture, выберите подходящий профиль и проверьте прямое подключение. Затем на тестовом устройстве, где прямой адрес профиля недоступен, включите **Обход блокировок** и проверьте HTTPS через Fracture. Убедитесь, что обычный клиент Xray подключается напрямую. После проверки [включите автозапуск creator и publisher]({{< relref "telemost" >}}).

| Что видно | Что проверить |
| --- | --- |
| HTTP 200 без `Fracture-Capabilities` | Заголовок discovery дошёл до нужного `location`, байты исходного ответа совпадают с `subscription_digest`, ответ без сжатия, срок записи актуален. |
| HTTP 404 или 403 | Значение `target` точно совпадает с путём и параметрами запроса, исходная подписка доступна. |
| Capabilities возвращает HTTP 410 или 409 | Получите новый тикет. Если тело подписки изменилось, пересчитайте отпечатки, увеличьте ревизию и перезапустите publisher. |
| В манифесте `profiles: []` | Идентификатор и отпечаток совпадают с одним подходящим профилем XHTTP `stream-up`. Проверьте дубли, `downloadSettings` и изменения ссылки или JSON панели. |
| Fracture видит привязку, но реле не соединяется | Проверьте допуск гостя в комнату, отпечаток публичного ключа creator, список разрешённых клиентов и локальный inbound Xray. |

После проверки удалите рабочие копии тел и заголовков. Файлы службы с закрытым доступом нужны для перезапуска.
