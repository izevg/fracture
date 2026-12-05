<div align="center">

<img src="docs/site/static/media/fracture-app.png" width="144" alt="Fracture logo">

# Fracture

An open-source Xray client for macOS, Windows, Linux, and Android.

Use a system proxy or a VPN tunnel with the Xray or 3x-ui subscription you already have.
If the subscription advertises an eligible signaling channel, you can opt in to use it when Direct is unavailable.

[![CI](https://github.com/izevg/fracture/actions/workflows/ci.yml/badge.svg)](https://github.com/izevg/fracture/actions/workflows/ci.yml)
[![Documentation](https://github.com/izevg/fracture/actions/workflows/pages.yml/badge.svg)](https://izevg.github.io/fracture/)
[![Release](https://img.shields.io/github/v/release/izevg/fracture)](https://github.com/izevg/fracture/releases/latest)
[![License MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](LICENSE)

[Download](https://github.com/izevg/fracture/releases/latest) ·
[English documentation](https://izevg.github.io/fracture/) ·
[Документация на русском](https://izevg.github.io/fracture/ru/)

[Set up Xray or 3x-ui](https://izevg.github.io/fracture/server/first-server/) ·
[Add a relay to your subscription](https://izevg.github.io/fracture/server/relay-discovery/) ·
[DPI and TSPU research](https://izevg.github.io/fracture/research/dpi-tspu/)

</div>

## Install

| Platform | Package |
| --- | --- |
| macOS, Apple Silicon | DMG |
| Windows, x64 | EXE or MSI |
| Linux, amd64 | DEB or RPM. AppImage uses the service from either package. |
| Android, arm64 | Signed APK. AAB for app-store distribution. |

On macOS, drag **Fracture.app** into **Applications**. If an older official ad-hoc-signed build is blocked, use **Privacy & Security → Open Anyway** or run the following commands on the installed app.

```bash
xattr -dr com.apple.quarantine "/Applications/Fracture.app"
open "/Applications/Fracture.app"
```

When prompted, select **Install service** and confirm the macOS administrator request. Import your subscription, select a profile and connect. [Install in English](https://izevg.github.io/fracture/guide/install/) · [Установка на русском](https://izevg.github.io/fracture/ru/guide/install/)

## Connection modes

| Mode | Use it when |
| --- | --- |
| **Proxy** | Your desktop applications honor system proxy settings or use the local HTTP/SOCKS listener. |
| **Tunnel** | You want desktop traffic routed through a virtual interface. |
| **Android VPN** | You want Android to route traffic through Fracture using its VPN API. |

## Connection paths

| Path | Requirements |
| --- | --- |
| **Direct** | The selected Xray server is reachable. |
| **ICE Signaling Channel** | An eligible profile and valid signaling credentials. |
| **WebRTC Signaling Channel** | An eligible profile with an active media signaling binding from the operator's subscription. |

Signaling channels require consent and are available in supported desktop Proxy and Android VPN builds. Ordinary Xray clients continue to use the existing subscription and Direct endpoint. [Architecture](docs/architecture/overview.md) · [Signaling relays](https://izevg.github.io/fracture/server/signaling-relays/)

## Contribute

Start with the [development setup](docs/development/setup.md) and [contribution guide](CONTRIBUTING.md). Build the bilingual documentation locally from `docs/site` with Hugo 0.157.0 and Node.js 24.

```bash
cd docs/site
npm ci --ignore-scripts
npm run build
npm run preview
```

Fracture is distributed under the [Mozilla Public License 2.0](LICENSE). See [relay notices](build/relay/NOTICE.md) for bundled relay components.
