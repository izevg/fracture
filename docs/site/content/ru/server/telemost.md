+++
title = "Настройка реле Телемоста"
description = "Подготовьте локальный inbound Xray, выпустите клиентские сертификаты и запустите creator через systemd."
weight = 10
+++

Fracture v1.1.0 поддерживает реле Телемоста в режиме **Proxy** на компьютере и в VPN-службе на Android. Публичный профиль Xray остаётся доступен для прямого подключения. Реле входит в вашу комнату Телемоста и передаёт соединение клиента в локальный inbound Xray на VPS.

Начните с рабочего [сервера Xray или 3x-ui]({{< relref "first-server" >}}) и отдельной HTTPS-подписки для пользователя. После запуска реле [добавьте discovery к подписке]({{< relref "relay-discovery" >}}).

## 1. Подготовьте публичный профиль и локальный inbound

Оставьте действующие inbounds и подписки. Для пользователей реле добавьте профиль VLESS с **REALITY**, **XHTTP** и явно заданным режимом **stream-up**. Сначала проверьте, что этот профиль работает напрямую. В 3x-ui создайте профиль в разделе **Inbounds** и скопируйте ссылку подписки нужного пользователя. Для нового публичного профиля выберите свободный порт. Оставьте поле VLESS flow пустым и отключите XHTTP `downloadSettings`.

Добавьте второй inbound с теми же UUID, путём XHTTP, целью REALITY, именами сервера, приватным ключом и short ID. Укажите адрес прослушивания `127.0.0.1` и порт `14443`. В отдельном Xray добавьте этот объект в массив `inbounds`. В 3x-ui используйте соответствующие поля входящего подключения. В подписке укажите **публичный** адрес профиля. Creator подключится к локальной копии.

```json
{
  "listen": "127.0.0.1",
  "port": 14443,
  "tag": "telemost-backend",
  "protocol": "vless",
  "settings": {
    "decryption": "none",
    "clients": [{ "id": "REPLACE_XHTTP_CLIENT_UUID" }]
  },
  "streamSettings": {
    "network": "xhttp",
    "security": "reality",
    "xhttpSettings": { "path": "/xhttp", "mode": "stream-up" },
    "realitySettings": {
      "target": "REPLACE_TLS_TARGET:443",
      "serverNames": ["REPLACE_TLS_TARGET"],
      "privateKey": "REPLACE_XHTTP_SERVER_PRIVATE_KEY",
      "shortIds": ["REPLACE_XHTTP_SHORT_ID"]
    }
  }
}
```

Проверьте конфигурацию Xray перед применением. Убедитесь, что Xray слушает `127.0.0.1:14443` на VPS и порт недоступен из Интернета. Creator сам подключается к провайдеру, входящее правило файрвола ему не требуется.

## 2. Подготовьте комнату и сертификаты

Создайте комнату в [Яндекс Телемосте](https://telemost.yandex.ru/). Сохраните ссылку-приглашение HTTPS одной строкой в закрытом файле `room.url`. Если включён допуск гостей, организатору нужно впустить creator. Поддерживаются ссылки на `telemost.yandex.ru` и `telemost.360.yandex.ru`. [Сетевые требования провайдера](https://yandex.ru/support/yandex-360/business/admin/ru/network-settings)

В закрытом каталоге выпустите сертификат creator и сертификат тестового клиента. Creator проверяет клиентский сертификат по вашему CA и списку разрешённых публичных ключей. Fracture сверяет отпечаток публичного ключа creator. После выпуска клиентского сертификата храните ключ CA отдельно.

```bash
umask 077
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -days 90 -subj '/CN=Fracture Relay CA' -keyout ca.key -out ca.crt \
  -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,cRLSign'
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -days 30 -subj '/CN=Fracture creator' -keyout creator.key -out creator.crt \
  -addext 'basicConstraints=critical,CA:FALSE' -addext 'extendedKeyUsage=serverAuth'
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes \
  -subj '/CN=Fracture pilot client' -keyout client.key -out client.csr
printf '%s\n' 'basicConstraints=critical,CA:FALSE' 'extendedKeyUsage=clientAuth' > client.ext
openssl x509 -req -in client.csr -CA ca.crt -CAkey ca.key -CAcreateserial \
  -days 7 -extfile client.ext -out client.crt
openssl verify -purpose sslclient -CAfile ca.crt client.crt
openssl x509 -in client.crt -pubkey -noout |
  openssl pkey -pubin -outform DER |
  openssl dgst -sha256 -r | cut -d ' ' -f 1 > client.spki
```

Соберите Linux-бинарник creator из репозитория Fracture на машине для сборки. Для VPS с ARM64 подставьте `arm64` вместо `amd64`. Повторно проверьте SHA-256 бинарника после копирования на VPS.

```bash
./build/relay/build-creator.sh linux amd64
shasum -a 256 target/relay/linux-amd64/fracture-telemost-creator
```

## 3. Установите и запустите creator

Соберите конфиг в том же закрытом каталоге, где находятся `room.url` и сертификаты. Creator использует свой ключ, публичный сертификат CA и отпечаток ключа клиента. `client.crt` и `client.key` понадобятся при настройке publisher в следующей инструкции.

```bash
jq -n --rawfile room room.url --rawfile creator creator.crt \
  --rawfile key creator.key --rawfile ca ca.crt --rawfile pin client.spki '
{
  backend_addr: "127.0.0.1:14443",
  room_uri: ($room | rtrimstr("\n")),
  guest_only: true,
  publish_silent_audio: true,
  creator_cert_pem: $creator,
  creator_key_pem: $key,
  client_ca_pem: $ca,
  allowed_client_spki_sha256: [($pin | rtrimstr("\n"))]
}' > creator.json
```

Скопируйте на VPS бинарник creator, `creator.json`, [базовый unit](https://github.com/izevg/fracture/blob/main/deploy/relay/systemd/fracture-relay%40.service) и [drop-in Телемоста](https://github.com/izevg/fracture/tree/main/deploy/relay/systemd/fracture-relay%40telemost.service.d). На VPS из этой папки:

```bash
sudo install -D -m 0755 fracture-telemost-creator /usr/local/libexec/fracture/fracture-telemost-creator
sudo install -D -m 0600 creator.json /etc/fracture/relay/telemost/creator.json
sudo install -m 0644 'fracture-relay@.service' /etc/systemd/system/
sudo install -D -m 0644 10-creator.conf \
  /etc/systemd/system/fracture-relay@telemost.service.d/10-creator.conf
sudo systemctl daemon-reload
sudo systemctl start fracture-relay@telemost.service
sudo systemctl is-active fracture-relay@telemost.service
```

Systemd передаёт `creator.json` через `LoadCredential`. Если включён допуск гостей, впустите creator с аккаунта организатора. Статус `active` подтверждает запуск процесса. Подключение проверяется после настройки discovery.

## 4. Опубликуйте discovery и включите автозапуск

1. По [инструкции discovery]({{< relref "relay-discovery" >}}) установите publisher, настройте маршруты Nginx и проверьте привязку в ответе на подписку.
2. Импортируйте HTTPS-подписку во Fracture и проверьте прямое подключение. На тестовом устройстве, где прямой адрес недоступен, включите **Обход блокировок** и проверьте HTTPS и полную загрузку файла через выбранный профиль. Убедитесь, что обычный Xray-клиент продолжает подключаться напрямую.
3. Перезапустите обе службы и повторите проверки. Затем включите автозапуск:

```bash
sudo systemctl enable fracture-relay@telemost.service fracture-relay-publisher.service
sudo systemctl is-enabled fracture-relay@telemost.service fracture-relay-publisher.service
```

Обновляйте комнату, сертификаты и запись publisher до окончания срока действия. При изменении записи повышайте номер ревизии. Для отката уберите discovery-маршруты, остановите тестовый creator, удалите отпечаток клиента из списка разрешённых и проверьте Direct. [Инструкции по тестированию и откату](https://github.com/izevg/fracture/tree/main/deploy/relay/runbook)
