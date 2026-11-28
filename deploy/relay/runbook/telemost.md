# Telemost creator preparation

Build the Linux creator with `build/relay/build-creator.sh linux amd64` and
record its SHA-256. Record the direct Xray baseline and arm the
[rollback timer](rollback.md#prepare-before-changing-a-vps) before installing
files on the VPS. Install the verified binary at
`/usr/local/libexec/fracture/fracture-telemost-creator` with owner `root:root`
and mode `0755`. Install the [base unit](../systemd/fracture-relay@.service)
and the [Telemost drop-in](../systemd/fracture-relay@telemost.service.d/10-creator.conf)
under `/etc/systemd/system`.

For an existing test room, set `guest_only` to `true` and use the operator's
HTTPS invitation. A guest waits for the organizer if the provider requires
admission. Put the
invitation, creator key and client authorization in
`/etc/fracture/relay/telemost/creator.json` with owner `root:root` and mode
`0600`. The unit passes it through the systemd credential directory. The
guest connects outbound and leaves room moderation to the
organizer. The exact `telemost.yandex.ru` and `telemost.360.yandex.ru` domains
are both official invitation origins.
[Provider network settings](https://yandex.ru/support/yandex-360/business/admin/ru/network-settings)

For the tested Android and macOS configuration, set
`"publish_silent_audio": true` alongside `"guest_only": true` in
`/etc/fracture/relay/telemost/creator.json`. The creator and both clients
publish generated silence through their Opus tracks while the relay runs.

Use the same loopback TCP backend as the VK service, for example `127.0.0.1:14443`. The creator authenticates
the client certificate before opening that connection and exposes a single
logical stream. Check the creator SPKI pin, allowed client certificate,
revocation, refusal of an old joiner and refusal of any other destination
before publishing the binding. Record provider admission, WebRTC connection,
relay configuration acknowledgment, successful HTTPS requests and a full
download with a matching SHA-256 through the authenticated Xray profile.

## Verify the signed Android package

Install the release APK on a disposable device. Import the pilot subscription in
Fracture and keep the bypass switch off for the first connection. Block the
selected profile's direct endpoint only on the test device. After Direct fails,
confirm that Fracture offers to try the bypass and accept the offer in the app.

Verify that the subscription origin served the capabilities response, the app
owns the VPN interface, and an independent client can reach HTTPS through that
interface while the direct-endpoint rule still records denied traffic. Then
disconnect, remove the test rules, and repeat the legacy direct check. Record the
APK digest and outcomes without including the subscription or room URL.

## Start and verify the service

1. Run `systemd-analyze verify fracture-relay@telemost.service`, reload the
   unit manager and start `fracture-relay@telemost.service`.
2. Check that the service is active, record its nonempty `InvocationID` and
   run the authenticated relay and direct checks. Restart the service,
   confirm that it is active with a new `InvocationID`, and run both checks
   again with fresh connections.
3. After both checks pass, use `systemctl enable fracture-relay@telemost.service`
   and confirm that `systemctl is-enabled fracture-relay@telemost.service`
   returns `enabled`. Follow the [rollback procedure](rollback.md) if a check fails.

`max_lifetime_seconds` optionally limits how long the creator stays in the room.
When that deadline expires, the process exits successfully and the unit's
`Restart=on-failure` policy leaves it stopped. For an ongoing deployment,
track the authorized room's lifetime separately and verify each replacement
before advertising its binding.

When the room, credentials or readiness expiry changes, advance the publisher
revision and set the updated binding lifetime to the earliest expiry. On
rollback, close the room and active streams, revoke the client certificate,
then disable the creator instance. Repeat the authenticated direct check.
