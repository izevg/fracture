# Security policy

## Supported versions

Only the latest minor release receives security fixes.

## Reporting a vulnerability

Do not open a public issue. Report privately through [GitHub Security Advisories](https://github.com/izevg/fracture/security/advisories/new). Include affected version, platform, reproduction steps and impact.

You can expect an acknowledgement within 7 days. Fixes are released as a patch version and credited in [CHANGELOG.md](CHANGELOG.md) unless you ask otherwise.

## Scope

In scope: the privileged service and its local IPC (peer authentication), OS proxy and route adapters, the Android VPN service, installers and update artifacts.

Out of scope: vulnerabilities in vendored `third_party/xray-core` and `third_party/libXray` that are not specific to how Fracture uses them (report those upstream), and issues requiring an already-compromised root or administrator account.

## Secrets

Never include subscription URLs or credentials in reports, issues or commits.
