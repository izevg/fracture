# Linux desktop Proxy

The GNOME Proxy path is verified with an installed Debian 12 arm64 package. The graphical login lifecycle and the rest of the Linux release matrix still need acceptance.

## Session ownership

`proxy-service` continues to own the selected mode, Xray, the mixed inbound, and connect/disconnect ordering. Its Linux systemd unit runs as root with `ProtectHome=yes`. GNOME stores proxy settings in the desktop user's dconf database and takes writes through that user's D-Bus session. Apply and restore those settings in an unprivileged process in the same session. [GNOME GSettings administration](https://teams.pages.gitlab.gnome.org/Websites/help.gnome.org/system-admin-guide/gsettings-browse.html)

| Component | Integration point | Responsibility |
| --- | --- | --- |
| Daemon actor | `crates/proxy-service/src/strategy/platform.rs` and the Proxy strategy | Bind Proxy to an authenticated user session. Start Xray and verify the listener before requesting settings apply. Publish connected after apply is confirmed. Restore before stopping Xray on disconnect or switching to Tunnel. |
| IPC transport | `crates/proxy-ipc/src/transport/unix.rs` and the service request handler | Authenticate the user-session process with Unix peer credentials on the existing system socket. Scope its lease to that UID and connection generation. Use typed messages for prepare, applied, restore and error. |
| User-session process | GNOME adapter in `crates/proxy-os` with GIO enabled by the Linux user-session target | Own the per-user snapshot and apply/restore transaction. Hold the lease on the authenticated IPC stream. Restore on lease loss, timeout or shutdown and reconcile any saved snapshot on startup. |
| Linux packaging | `apps/fracture-multiplatform/bundle/linux` | Start the session process under the systemd user manager with restart on failure. Connect it to the graphical session lifecycle and leave the system service sandbox and privileges as they are. |
| Desktop UI | `apps/fracture-multiplatform/tauri/commands` | Render the daemon's capabilities and typed outcomes. Offer Proxy when the user-session process has verified that its desktop backend is available and writable. |

Keep the long-lived control channel separate from individual UI requests so closing the UI and disconnecting the VPN remain distinct operations. A replacement session process restores its persisted snapshot before registering another lease. A second UID cannot adopt the existing lease. Identify the owner with kernel credentials and use fixed product paths in the process that owns them. [systemd user session targets](https://www.freedesktop.org/software/systemd/man/254/systemd.special.html)

The `fracture-proxy-session` binary opens the existing system socket and verifies that its peer UID is root. Its first length-prefixed frame identifies the desktop proxy protocol and version. The listener derives the desktop UID from the connection and checks socket-group authorization before dispatching registration. Once accepted, the connection exchanges typed Apply and Restore operations with one acknowledgement per operation. Closing the control socket causes the session process to roll back. The snapshot lives under `$XDG_STATE_HOME/fracture`, using `$HOME/.local/state` when the variable is absent or invalid. [XDG Base Directory Specification](https://specifications.freedesktop.org/basedir/latest/)

## GNOME settings transaction

Capture the user's original values for `mode`, `ignore-hosts`, the HTTP, HTTPS and SOCKS `host` and `port` keys, and HTTP `use-authentication`. Store the absence of a user value explicitly, so rollback uses `reset` and the current administrator or schema default applies. Keep PAC URL and stored proxy credentials untouched. The root schema `org.gnome.system.proxy` owns the HTTP, HTTPS and SOCKS child settings. [GNOME proxy schema](https://browse.dgit.debian.org/gsettings-desktop-schemas.git/tree/schemas/org.gnome.system.proxy.gschema.xml.in?h=archive%2Fdebian%2F3.38.0-1&id=d352a9ca9669b4f5021463bcdbbe2a1a350f68f5)

1. Verify the schema, session backend and writability. Durably store the old values and intended applied values in the user's Fracture state directory before applying.
2. Set up a delayed transaction on the root `GSettings` instance. Read its child instances after enabling delay. In one apply, set `manual`, the bypass list, all three endpoints to the service's configured loopback listener, and HTTP authentication to `false`. Call `sync` and verify the changed values in a fresh settings handle before acknowledging. [Delayed child settings](https://gnome.pages.gitlab.gnome.org/gtk/gio/method.Settings.get_child.html) · [Pending writes](https://gnome.pages.gitlab.gnome.org/gtk/gio/type_func.Settings.sync.html)
3. On rollback, compare each key with the value Fracture wrote and restore it if it still matches. Verify the rollback and clear the snapshot only after the restore transaction succeeds. The comparison preserves edits already visible at the start of rollback. GSettings does not provide an atomic compare-and-set for writes racing the rollback. If the preflight or write fails, report a typed error and have the daemon roll back the engine start. [Explicit user values](https://gnome.pages.gitlab.gnome.org/gtk/gio/method.Settings.get_user_value.html)

GNOME is the first desktop backend covered by this design. KDE uses a separate KIO proxy backend and requires its own support and acceptance checks. Headless sessions without a supported desktop backend keep Tunnel available. [KDE KProtocolManager](https://api.kde.org/kprotocolmanager.html)

## Evidence and acceptance

The Linux-only `proxy-os/gnome-session` feature builds the adapter for the future unprivileged session process. The default system service build keeps its existing dependencies.

Run the real settings tests as a regular Linux user with `dbus-run-session`, dconf, GNOME schemas and the GIO GNOME proxy resolver installed. The test creates its own session bus and temporary XDG directories for each case.

```sh
cargo test --locked -p proxy-os --features gnome-session --test gnome_session -- \
  --ignored --exact linux_dconf_proxy_session
```

The adapter tests on Debian 12 covered GIO selection of the HTTP and SOCKS endpoints and a direct bypass. The recovery test terminates the applying process without cleanup, then starts a new owner and checks the original PAC mode, the HTTP authentication setting and previously unset keys. Separate cases verify that a later user edit survives rollback and that a second owner or apply cannot overwrite the snapshot. These tests use dconf `0.40.0`, GLib `2.74.6` and GNOME schemas `43.0`. They exercise settings and GIO resolution in isolation from the Fracture daemon and Xray.

The integration test `desktop_session` runs the actual worker as a regular user in a disposable D-Bus session. It uses a root-owned Fracture IPC listener to apply and restore GNOME settings, exercise a second apply followed by socket loss, and check that an ordinary IPC client still works on the same listener. The test fixture drives the operations in place of the connection actor.

A separate case uses the connection actor and Linux session registry with real dconf and a controlled engine/listener. It checks that Connect applies GNOME Proxy only after the listener is ready, Disconnect restores the previous PAC, and terminating the desktop worker restores PAC and stops the engine. Connect without an available session fails before changing the mode or starting the engine. The socket status response offers Proxy to callers with an authenticated registered desktop session.

The Debian arm64 package `Fracture_1.0.7_arm64.deb` from `1493774` passed a clean install and removal on Debian 12. The installed binaries imported a temporary VLESS/REALITY subscription. The GNOME resolver selected the Fracture port and an independent HTTPS request through the bundled Xray 26.3.27 returned `200`. Both an explicit Disconnect and stopping the system service restored the original PAC settings. The install and removal scripts created and removed the global systemd user-unit link. The test launched the installed binaries in an isolated D-Bus session. [Linux packaging](../packaging/linux.md)

For packaged acceptance, verify Proxy selection in a graphical session, HTTPS egress through the actual Xray inbound and a clean disconnect. Repeat with an existing manual proxy and with a PAC profile. Verify recovery after daemon and session-process crashes, logout and mode switch. Verify the unsupported and locked-down session responses and confirm another UID's settings are untouched. Record Proxy and Tunnel outcomes independently in the [public release matrix](../release/RELEASING.md#readiness-for-a-public-repository).
