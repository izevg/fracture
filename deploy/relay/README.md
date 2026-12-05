# Fracture relay pilot

The deployment bundle contains separate systemd instances for VK and Telemost
and a subscription-origin publisher. It also includes an isolated ingress
sample and example credential files. Install each service independently.

- [Canary procedure](runbook/canary.md)
- [Rollback](runbook/rollback.md)
- [Telemost creator preparation](runbook/telemost.md)
- [Ссылки для пилота VK и Телемоста](runbook/operator-inputs.md)
- [Subscription wire contract](../../docs/architecture/wl-bypass/contract/manifest.md)

The VK server is built from pinned Turnable v0.8.7 with Fracture's patch.
The patched server uses the same 1220-byte mpath packet size for downloads
that Fracture clients use for uploads. [Turnable patch](../../build/relay/patches/turnable-v0.8.7.patch)
· [Canary build](runbook/canary.md#data-plane)
