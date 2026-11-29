+++
title = "Реле через Телемост"
description = "Запустите creator на Linux VPS и объявите его через авторизованную подписку."
weight = 10
+++

Во Fracture 1.1.0 на компьютере реле доступно в режиме **Proxy**. На Android реле использует фоновый VPN-сервис. Для работы нужны комната Телемоста, которой управляет оператор, и подходящий профиль VLESS/REALITY с XHTTP `stream-up`.

## 1. Сохраните прямое подключение

Оставьте действующий публичный входящий порт Xray или 3x-ui и HTTPS-подписку. Для реле добавьте на VPS отдельный вход Xray на **loopback**. В примере это TCP `127.0.0.1:14443`. Он должен принимать того же клиента VLESS и параметры REALITY/XHTTP из выбранного профиля. До развёртывания проверьте обычное прямое подключение с авторизацией.

## 2. Подготовьте участника Телемоста

Создайте комнату, которой вы управляете, и сохраните официальную ссылку приглашения. Если требуется допуск гостей, организатор должен быть доступен. Выпустите сертификат creator и отдельные сертификаты клиентов от частного CA. Рассчитайте SHA-256 DER-структуры SubjectPublicKeyInfo для каждого сертификата.

```bash
openssl x509 -in creator.crt -pubkey -noout \
  | openssl pkey -pubin -outform DER \
  | openssl dgst -sha256
```

Соберите creator на машине разработки. Установите на VPS проверенный бинарник и units systemd.

```bash
./build/relay/build-creator.sh linux amd64
shasum -a 256 target/relay/linux-amd64/fracture-telemost-creator
```

Установите бинарник в `/usr/local/libexec/fracture/fracture-telemost-creator`. Скопируйте [базовый unit](https://github.com/izevg/fracture/blob/main/deploy/relay/systemd/fracture-relay%40.service) и [drop-in Телемоста](https://github.com/izevg/fracture/tree/main/deploy/relay/systemd/fracture-relay%40telemost.service.d) в `/etc/systemd/system`. Запишите `/etc/fracture/relay/telemost/creator.json` с владельцем `root:root` и правами `0600`. Замените все заполнители своими данными. Для полей PEM вставьте полные строки с переводами строк в формате JSON.

```json
{
  "backend_addr": "127.0.0.1:14443",
  "room_uri": "https://telemost.yandex.ru/j/REPLACE_ROOM_ID",
  "guest_only": true,
  "publish_silent_audio": true,
  "creator_cert_pem": "REPLACE_WITH_CREATOR_CERT_PEM",
  "creator_key_pem": "REPLACE_WITH_CREATOR_PRIVATE_KEY_PEM",
  "client_ca_pem": "REPLACE_WITH_CLIENT_CA_CERT_PEM",
  "allowed_client_spki_sha256": ["REPLACE_WITH_CLIENT_SPKI_SHA256"]
}
```

Unit передаёт JSON через `LoadCredential`. Creator инициирует исходящее подключение к Телемосту, проверяет сертификат клиента по CA и списку разрешённых ключей, затем открывает соединение с единственным заданным входом Xray. Храните закрытые ключи, приглашение и реквизиты подписки вне публичных журналов и репозиториев.

## 3. Включите discovery для одной подписки

На Linux соберите издателя командой `cargo build --locked --release -p relay-publisher`. [Unit издателя](https://github.com/izevg/fracture/blob/main/deploy/relay/systemd/fracture-relay-publisher.service) ожидает бинарник в `/usr/local/libexec/fracture/relay-publisher`, инвентарь в `/etc/fracture/relay/publisher/config.json` и 32 байта ключа билетов в `/etc/fracture/relay/publisher/ticket-key`. Создайте ключ командой `openssl rand -out ticket-key 32` в закрытом каталоге. Сохраните оба файла с правами `0600`.

Возьмите [пример инвентаря](https://github.com/izevg/fracture/blob/main/deploy/relay/publisher/config.example.json). Укажите действующий домен подписки в `origin_host` и локальный адрес панели в `upstream`. В примере upstream слушает `127.0.0.1:18080`, издатель — `127.0.0.1:18191`.

Добавьте запись в `subscriptions`. Задайте `subscriber_id`, точный авторизованный путь с query в `target`, растущую `revision`, Unix-время UTC в `expires_at` и SHA-256 исходных байтов подписки в `subscription_digest`. Каждая запись в `profiles` содержит `profile_identity`, `outbound_digest`, `node_id` и `transports`. Рассчитайте идентификатор и хэш профиля функциями канонизации исходящего профиля из того же checkout. [Контракт и тестовый вектор](https://github.com/izevg/fracture/blob/main/docs/architecture/wl-bypass/contract/manifest.md#тестовый-вектор-для-издателя-и-клиента)

Вставьте объект ниже в массив `transports` профиля. Вместо `0` поставьте срок действия записи подписчика. Здесь нужны хэш публичного ключа creator и сертификат с закрытым ключом **клиента**.

```json
{
  "binding_id": "telemost-canary",
  "wire_version": 1,
  "expires_at": 0,
  "provider": "telemost_sfu",
  "parameters": {
    "room_uri": "https://telemost.yandex.ru/j/REPLACE_ROOM_ID",
    "creator_spki_sha256": "REPLACE_WITH_CREATOR_SPKI_SHA256",
    "client_cert_pem": "REPLACE_WITH_CLIENT_CERT_PEM",
    "client_key_pem": "REPLACE_WITH_CLIENT_PRIVATE_KEY_PEM"
  }
}
```

На том же HTTPS origin направьте к издателю запросы тестовой подписки с `Fracture-Discovery: 1` и защищённый путь capabilities. Обычные запросы подписки оставьте на текущем upstream. Отключите кэширование и запись URI для этих путей. Издатель проверяет право подписчика при обоих запросах и отдаёт исходные байты подписки. [Пример Nginx](https://github.com/izevg/fracture/tree/main/deploy/relay/ingress)

## 4. Проверьте и включите автозапуск

1. Выполните `systemd-analyze verify fracture-relay@telemost.service fracture-relay-publisher.service`, затем `systemctl daemon-reload` и запустите оба unit.
2. Проверьте сервисы и тестовую подписку на отдельном устройстве. Сначала убедитесь, что Direct работает. Заблокируйте адрес прямого сервера на этом устройстве, разрешите реле в приложении и проверьте HTTPS и полную загрузку через исходный профиль Xray. Проверьте отказ для неавторизованного клиента и повторите прямой тест обычным клиентом Xray.
3. Перезапустите оба сервиса и повторите проверки. После успеха выполните `systemctl enable fracture-relay@telemost.service fracture-relay-publisher.service`.
4. До истечения срока замените комнату или сертификаты и увеличьте ревизию. При откате отзовите клиентский ключ, остановите creator, снимите discovery и повторите прямую проверку. [Регламент теста и отката](https://github.com/izevg/fracture/tree/main/deploy/relay/runbook)
