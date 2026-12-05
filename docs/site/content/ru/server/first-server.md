+++
title = "Поднять первый сервер Xray"
description = "Подготовьте VPS, установите Xray-core или 3x-ui и проверьте Direct до настройки реле."
weight = 5
+++

## Что стоит на сервере

[Xray-core](https://github.com/XTLS/Xray-core) принимает VLESS-подключения на VPS и отправляет трафик дальше. [3x-ui](https://github.com/MHSanaei/3x-ui) — веб-панель для управления Xray-core, клиентами и подписками. Fracture — клиент на вашем устройстве.

| Вариант | Когда использовать |
| --- | --- |
| [Xray-core](https://xtls.github.io/en/document/install.html) | Вы хотите управлять конфигом JSON и службой systemd сами. Для подключения выдайте каждому клиенту VLESS-ссылку. |
| [3x-ui](https://docs.sanaei.dev/docs/) | Нужны веб-панель, управление клиентами и HTTPS-подписки. Xray-core запускается под управлением панели. |

## Подготовьте VPS

1. Возьмите VPS с поддерживаемым Linux. Проверьте вход по SSH и доступ к консоли восстановления у провайдера.
2. Выберите свободный публичный TCP-порт для Xray. Откройте его в firewall сервера и в панели провайдера. В примере используется `443`. Если на том же IP его уже занимает веб-сервер, выберите другой порт.
3. Если у VPS будет доменное имя, направьте A- или AAAA-запись на VPS и проверьте её с клиентской сети. Для выдачи подписок через панель подготовьте доверенный HTTPS-адрес.
4. Синхронизируйте часы. Доступ к админ-панели ограничьте своей административной сетью или SSH-туннелем. Смените начальные реквизиты панели.

## Вариант A · 3x-ui

1. Установите 3x-ui. Выполните шаги **First login** из документации панели, чтобы настроить безопасный вход. [Официальное руководство](https://docs.sanaei.dev/docs/)
2. В **Inbounds** создайте вход VLESS. Укажите TCP-порт, транспорт **RAW/TCP** и **REALITY**. Сгенерируйте пару ключей и short ID. Укажите TLS-цель и имя сервера по руководству REALITY. [Документация входящих подключений](https://docs.sanaei.dev/docs/config/inbounds/)
3. Добавьте клиента с отдельным UUID и выберите `xtls-rprx-vision` для этого RAW/TCP-профиля. Сохраните и скопируйте VLESS-ссылку из записи клиента. Для подписки включите HTTPS и скопируйте URL клиента в формате с VLESS. [Настройки подписок](https://docs.sanaei.dev/docs/config/subscription/)

## Вариант B · отдельный Xray-core

Установите Xray-core по [официальной инструкции для Linux](https://xtls.github.io/en/document/install.html) и проверьте выбранную сборку. При установке официальным скриптом служба читает `/usr/local/etc/xray/config.json`. Создайте реквизиты на VPS.

```bash
xray uuid
xray x25519
openssl rand -hex 8
```

UUID идентифицирует клиента. Закрытый ключ X25519 оставьте в JSON сервера, публичный укажите в VLESS-ссылке. Короткий ID нужен на обеих сторонах. Выберите доступную TLS-цель с TLS 1.3 и HTTP/2 по [документации REALITY](https://xtls.github.io/en/config/transport.html#realityobject).

```json
{
  "log": { "loglevel": "warning" },
  "inbounds": [{
    "listen": "0.0.0.0",
    "port": 443,
    "protocol": "vless",
    "settings": {
      "decryption": "none",
      "clients": [{ "id": "REPLACE_CLIENT_UUID", "flow": "xtls-rprx-vision" }]
    },
    "streamSettings": {
      "network": "raw",
      "security": "reality",
      "realitySettings": {
        "target": "REPLACE_TLS_TARGET:443",
        "serverNames": ["REPLACE_TLS_TARGET"],
        "privateKey": "REPLACE_SERVER_PRIVATE_KEY",
        "shortIds": ["REPLACE_SHORT_ID"]
      }
    }
  }],
  "outbounds": [{ "protocol": "freedom", "tag": "direct" }]
}
```

Сохраните конфиг с доступом только для пользователя службы. При официальной установке проверьте JSON и запустите или перезапустите службу.

```bash
sudo xray run -test -config /usr/local/etc/xray/config.json
sudo systemctl enable xray
sudo systemctl restart xray
sudo systemctl status xray --no-pager
```

Замените заполнители в ссылке для клиента. `YOUR_VPS_HOST` — адрес VPS, к которому подключается Fracture. В `sni` укажите имя TLS-цели из конфига.

```text
vless://REPLACE_CLIENT_UUID@YOUR_VPS_HOST:443?type=tcp&security=reality&flow=xtls-rprx-vision&fp=chrome&sni=REPLACE_TLS_TARGET&pbk=REPLACE_PUBLIC_KEY&sid=REPLACE_SHORT_ID#Direct
```

## Проверьте прямое соединение перед добавлением канала

Импортируйте VLESS-ссылку или подписку во Fracture. Выберите профиль и подключитесь в режиме **Proxy** с выключенным обходом. Проверьте HTTPS отдельным клиентом через локальный порт. По умолчанию это `12334`.

```bash
curl --proxy http://127.0.0.1:12334 --fail \
  https://connectivitycheck.gstatic.com/generate_204
```

Если подключение не проходит, сверяйте порт, UUID, часы, публичный ключ, short ID и имя сервера. Транспорт на клиенте и сервере должен совпадать. Этот вход также должен работать с обычным клиентом Xray.

В примере настроен профиль RAW/TCP для прямого соединения. Для альтернативного пути нужен отдельный совместимый профиль VLESS/REALITY с **XHTTP stream-up** и закрытый вход Xray. Подробнее в разделе [«Сигнальные реле»]({{< relref "signaling-relays" >}}). Разбор сбросов, зависаний и ошибок аутентификации есть в [разделе о DPI и ТСПУ]({{< relref "/research/dpi-tspu" >}}).
