# Roll back the relay canary

## Prepare before changing a VPS

Keep a recovery record for each VPS and each stage. For each pilot unit, file
and firewall rule record whether it already exists and whether the rollout
will create or replace it. Save copies of replaced files, their ownership,
permissions and fingerprints. Keep the rollback script root-owned and limit
it to those recorded resources. It must be safe to run again after a partial
deployment.

Arm the fallback on the VPS before applying the change. For example, with a
prepared script at `/run/fracture-pilot/rollback` and a unique stage name:

```sh
systemd-run --unit=fracture-pilot-data-rollback --on-active=10m \
  /run/fracture-pilot/rollback
systemctl is-active fracture-pilot-data-rollback.timer
```

Use a timer for the subscription stage with its own name and script. Set the
deadline to the agreed length of the test window. A failed legacy check calls
for immediate rollback. Use the independent SSH session to start the prepared
rollback service, then stop the timer and check the service result and the
legacy route. After a successful rollout, stop the timer and check the
service's start timestamp and journal to confirm it did not fire.

## Restore service

1. If the enrollment went live, publish a higher revision with an empty
   `profiles` array for affected subscribers, revoke the dedicated relay user
   and close its active connections. If the origin itself regressed, restore
   the previously validated subscription nginx configuration and run `nginx -t`
   before reloading. Check the active process and run an authenticated legacy
   request after reload.
2. On the canary VPS, stop the affected relay unit and restore its prior enable
   state. Remove the UFW rule created by the rollout by exact source,
   destination, protocol and port. Confirm the rule's comment and match before
   deletion and confirm only that rule disappears. For Telemost, revoke the
   pilot credentials and close the pilot room.
3. Stop and disable `fracture-relay-publisher.service` on the canary origin
   after nginx no longer points to it. Restore any replaced pilot files or
   enable states. Remove files created by this rollout and reload the systemd
   manager if the unit files changed.
4. Confirm the pilot listener is absent. Compare the nginx and Xray baseline
   fingerprints and verify authenticated direct traffic through both VPSs and
   the ordinary subscription response. Check that the revoked relay route
   fails, and retain a redacted evidence record.
