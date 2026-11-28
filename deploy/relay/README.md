# Fracture relay pilot

The deployment bundle contains separate systemd instances for VK and Telemost
and a subscription-origin publisher. It also includes an isolated ingress
sample and example credential files. Install each service independently.

- [Canary procedure](runbook/canary.md)
- [Rollback](runbook/rollback.md)
- [Telemost creator preparation](runbook/telemost.md)
- [Ссылки для пилота VK и Телемоста](runbook/operator-inputs.md)
- [Subscription wire contract](../../docs/architecture/wl-bypass/contract/manifest.md)

The VK binary is Turnable v0.8.7 Linux amd64, Git commit
`dc945325eb9794c031d401b3cf09168336115791`. Compare the downloaded artifact to
the [pinned digest](pins/turnable-linux-amd64.sha256).
[Upstream release](https://github.com/TheAirBlow/Turnable/releases/tag/v0.8.7)
