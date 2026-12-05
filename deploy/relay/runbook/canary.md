# Relay and subscription-origin canary

Choose one of the existing VPSs as the first canary. Record the existing Xray
TCP loopback inbound and select a dedicated relay enrollment. The examples use
UDP/26000 for VK, TCP/14443 for Xray, and TCP/18080 for the existing private
subscription HTTP upstream. Replace these with the deployment values where
necessary.

## Baseline

- Record the public TCP listeners at the chosen sites and authenticated direct Xray with a designated profile. Use a synthetic
  XHTTP/REALITY stream-up profile and a temporary isolated inbound for fixture
  tests. Run the loopback fixture with Python built with TLS 1.3 support,
  pinned Xray, OpenSSL and curl using `python3 deploy/relay/fixture/direct.py`.
  Record the fixture and production checks independently.
- Capture nginx and Xray configuration fingerprints, systemd process IDs,
  3x-ui restart count, loopback listener ownership and UFW state.
- Run an authenticated direct request through each VPS and fetch the legacy
  subscription from its HTTPS origin. Keep the exact legacy response digest
  and a private record of the current relay units, enabled states, installed
  file hashes and firewall rules. Store any backups with root-only access.
- Rehearse starting and stopping the relay with synthetic credentials and a
  synthetic backend in a private network namespace on one VPS at a time.
  Check that its listener disappears after teardown and repeat the live direct
  checks on both VPSs.
- Obtain [VK authorization for the pilot](operator-inputs.md#полномочия-для-vk-turn)
  and record the approved source addresses of traffic from the TURN allocation.
  Confirm that the authorized peer is the relay node's public UDP/26000 endpoint
  and that the port is available.

## Change window

- Apply the [rollback procedure](rollback.md) separately to the data plane and
  subscription origin. Prepare the exact recovery actions before each change.
  Keep an independent SSH session for recovery and arm a server-side systemd
  timer to run the prepared rollback if the operator loses contact.
- Use the existing loopback backend as recorded. If the pilot requires a
  change to a production inbound or to the public TCP stream, stop this
  rollout and prepare a separate change window for that dependency.
- After each change, repeat the direct Xray checks against both VPSs and the
  ordinary subscription GET before proceeding. Run the same checks after
  stopping and restarting the candidate. A failed baseline check triggers
  rollback. Cancel the timer only after all checks for the change pass.
- On macOS, use a separate Fracture proxy-mode instance with a test OS adapter,
  private config, state and log paths, a private IPC socket and free loopback
  ports for traffic and metrics. Use a private copy of the Xray executable so
  orphan cleanup matches only the test copy. Pass the proxy address explicitly
  to each test client. The normal proxy-mode strategy writes the system proxy
  settings. Use the test adapter anywhere a live VPN or system proxy is already
  in use.

## Data plane

1. Build the Linux amd64 server in the staging environment from the pinned
   sources with Fracture's mpath patch. Run the build from the Fracture checkout root.

   ```sh
   ./build/relay/ensure-upstream.sh
   (
     cd target/relay/upstream/turnable
     CGO_ENABLED=0 GOOS=linux GOARCH=amd64 go build -trimpath -o ../../turnable-linux-amd64 ./cmd
   )
   ```

   Install `target/relay/turnable-linux-amd64` as
   `/usr/local/libexec/fracture/turnable` and
   `vk/check-vk-config.py` as `/usr/local/libexec/fracture/check-vk-config.py`.
2. Create the VK credential at `/etc/fracture/relay/vk/server.json`, with
   root-only directory access and file mode 0600. Start from
   [the example](../vk/server.example.json). Use the dedicated test user, the
   authorized call identifier and the public address of the relay node. Set the route
   port to the active loopback Xray inbound. Write the same authorized port
   as a single decimal number in the root-owned
   `/etc/fracture/relay/vk/backend-port`. The unit checks the destination
   against this policy, as well as socket, relay mode and route authorization.
3. Install the unit and drop-in from [systemd](../systemd/). Verify
   `systemd-analyze verify fracture-relay@vk.service`, reload the unit manager
   and start `fracture-relay@vk.service`. Check status and the UDP/26000 socket
   before granting network access. A running unit establishes service
   readiness. An authenticated test request establishes transport readiness.
   The unit discards upstream stdout and stderr because Turnable can log
   user IDs. Use the preflight guard and the authorized probe for diagnostics.
4. Add the authorized UFW rule and keep its exact parameters for rollback.
   For an approved IPv4 allocation the form is
   `ufw allow proto udp from <relay-source-ip> to <pilot-destination-ip> port 26000 comment fracture-vk-pilot`.
   Match the rule to the approved source of relayed datagrams and verify that
   source during the controlled test. The binding's TURN server address is the
   address the client contacts to request the allocation.
5. Test the designated profile direct and through relay. In the test client
   environment, independently verify a direct TCP failure and relay TCP
   success through the same Xray inbound, plus denial of an unassigned route
   and an unknown relay identity. Stop and restart the service, retest, and
   enable automatic startup after the canary passes. Repeat the full procedure
   on the second VPS using its own rollback record.

### VK wire 2 acceptance

Load the provider-issued `turn_credentials` into a private staging copy of the
publisher inventory for the designated test subscriber. Use wire version 2 on
the `vk_turn` binding. Its `turnable_client.gateway` is the relay node's public
UDP endpoint. Match `turnable_client.proto`, `turnable_client.user_uuid`, the
route ID and public key to the staged server. The example uses SRTP and allows
16 peers per user. Set the client peer count within the server's limit. For
manually supplied TURN credentials, put the primary UDP endpoint in `address`
and any other UDP endpoints that share the same credentials in `extra_addresses`.
Keep the binding and manifest expiry within the TURN credential lifetime.
[Wire contract](../../../docs/architecture/wl-bypass/contract/manifest.md)

Use the temporary HTTPS origin in the canary before adding the binding at the
live origin. In the isolated macOS Proxy instance and on Android, deny the test
profile's direct endpoint and verify HTTPS through the authenticated Xray
outbound, including a full download with a matching SHA-256. Correlate the result
with the approved TURN datagram source at the relay node. Record only the chosen
provider, phase, status and digest. Repeat the legacy subscription and direct
Xray checks before publishing the binding to other subscribers.

## Subscription origin

1. Build with `cargo build --locked --release -p relay-publisher` for the
   origin host and record the binary digest. Record the origin baseline and
   arm its [rollback timer](rollback.md#prepare-before-changing-a-vps) before
   installing files. Install the binary and unit with root ownership. Store
   `config.json` and the 32-byte binary `ticket-key` under
   `/etc/fracture/relay/publisher/` with root-only access. systemd delivers
   those files to the process as `publisher.json` and `ticket-key`.
2. Use [the empty inventory](../publisher/config.example.json) as the starting
   configuration. For each canary subscriber define `subscriber_id`, exact
   origin-relative `target`, `revision`, `expires_at`,
   `subscription_digest` and `profiles`. A profile contains the wire v1 identity
   and outbound digest, node ID and transport entries. Use an enrollment only
   with an authoritative URL-token subscription. Verify upstream's exact
   byte representation using the native client headers before assigning
   a digest. Include only one matching profile per identity and outbound
   pair. Adopt the earliest provider and node readiness expiry for both
   manifest and binding and advance the revision whenever the data changes.
3. Validate credentials with `relay-publisher --check` in an environment with
   `CREDENTIALS_DIRECTORY` set to the staged publisher credential directory.
   Use a private staging copy with the same filenames systemd provides. Run
   `systemd-analyze verify fracture-relay-publisher.service`, reload the unit
   manager and start the unit on the disposable origin. Verify first GET,
   second GET, current authorization and repeatable manifest bytes for the
   same revision.
   Verify ordinary HTTP 200, discovery HTTP 200 with a ticket for a ready
   enrollment, and an authoritative HTTP 200 without a ticket when
   discovery withdraws the extension. Obtain a ticket immediately before
   forcing a failure on the disposable unit. Verify that `Restart=on-failure`
   starts an active unit with a new, nonempty `InvocationID`. Present the
   old ticket before its original TTL elapses and expect HTTP 410. Complete
   both requests with a fresh ticket. Stop the publisher and check that
   ordinary HTTP 200 still serves the legacy bytes while both discovery
   requests receive retryable HTTP 503.
4. Compare the existing origin's legacy response and authenticated direct
   route with the staged pass-through, including HTTP status, subscription
   headers and bytes. Review both [nginx snippets](../ingress/) in the
   disposable HTTPS canary. On the live origin, record its own baseline and
   arm its rollback before installing files. Add the relay-node enrollment
   after its authenticated provider test passes. Verify the live unit with
   `systemd-analyze verify fracture-relay-publisher.service`, then run
   `systemctl daemon-reload` and `systemctl start fracture-relay-publisher.service`.
   Verify activity and both
   discovery requests on loopback before routing discovery to the unit.
   Apply only the scoped nginx handlers after the authorized legacy check
   passes. Retest ordinary subscription, direct Xray, discovery and the ticket
   exchange through the live origin. Verify logs at each proxy and the private
   panel omit bearer paths, tickets and response bodies. Enable the unit
   with `systemctl enable fracture-relay-publisher.service` after these checks
   pass. Confirm `systemctl is-enabled fracture-relay-publisher.service`
   reports `enabled`.
