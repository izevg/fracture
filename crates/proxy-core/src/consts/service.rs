//! Service identity constants: launchd label, IPC endpoints, product dir names.

/// launchd label of the privileged macOS service. Read by the Tauri macOS
/// service installer and the install/uninstall scripts it renders.
pub const LAUNCHD_LABEL: &str = "io.fracture.service";

/// File name of the launchd plist registered for [`LAUNCHD_LABEL`].
pub const LAUNCHD_PLIST_NAME: &str = "io.fracture.service.plist";

/// Installed executable for the macOS unsigned LaunchDaemon.
pub const MACOS_UNSIGNED_SERVICE_PATH: &str = "/usr/local/bin/fracture-service";

/// Root-owned relay executable for the macOS unsigned LaunchDaemon.
pub const MACOS_UNSIGNED_RELAY_PATH: &str = "/Library/PrivilegedHelperTools/io.fracture.relay";

/// File name of the unix-domain IPC socket (every unix platform).
pub const SOCKET_FILE_NAME: &str = "fracture.sock";

/// Linux IPC socket, created by systemd `RuntimeDirectory=fracture`.
pub const LINUX_SOCKET_PATH: &str = "/run/fracture/fracture.sock";

/// Version of the Linux desktop proxy session carried on the service socket.
pub const DESKTOP_PROXY_VERSION: u8 = 1;

/// macOS (and generic unix) IPC socket path. Read by `proxy-ipc` and the
/// macOS uninstall script.
pub const UNIX_SOCKET_PATH: &str = "/var/run/fracture.sock";

/// Fallback IPC socket for platforms that are neither unix nor windows.
pub const FALLBACK_SOCKET_PATH: &str = "/tmp/fracture.sock";

/// Windows named pipe of the service IPC endpoint.
pub const WINDOWS_PIPE_NAME: &str = r"\\.\pipe\Fracture";

/// Service Control Manager name used by the Windows installer.
pub const WINDOWS_SERVICE_NAME: &str = "FractureService";

/// Product directory name on Windows (`%ProgramData%\Fracture`, `Program Files`).
pub const PRODUCT_DIR_WINDOWS: &str = "Fracture";

/// Windows tunnel adapter (wintun) alias that xray creates and `proxy-os` routes/DNS
/// are applied to. Rust-only: shared by `proxy-service` and the `proxy-os` fixtures.
pub const TUN_INTERFACE_WINDOWS: &str = "FractureTun";

/// Linux tunnel device name used by xray and the `ip`/`resolvectl` adapters. Rust-only.
pub const TUN_INTERFACE_LINUX: &str = "fracture0";

/// Product directory name on unix (`/etc/fracture`, `/usr/local/var/lib/fracture`).
pub const PRODUCT_DIR_UNIX: &str = "fracture";

/// File name of the persisted connect-overlay store inside the service state dir
/// (desktop) or app data dir (Android). canon.connect-carousel C6.
pub const OVERLAY_STORE_FILE_NAME: &str = "connect-overlays.json";

/// Client-side timeout (milliseconds) for the long `connect` IPC call: the
/// service runs the carousel probe inside it. canon.connect-carousel-amend1 R5.
pub const CONNECT_IPC_TIMEOUT_MS: u16 = 45_000;

/// Additional deadline for the desktop relay stage after the direct attempt fails.
/// Shared by the service actor and the tray IPC client.
pub const RELAY_CONNECT_BUDGET_MS: u64 = 75_000;

/// Cold SFU streams include both the relay handshake and the HTTPS request.
pub const TELEMOST_PROBE_TARGET_BUDGET_MS: u32 = 24_000;
/// Bound serial egress checks separately from preparation on Android.
pub const TELEMOST_EGRESS_BUDGET_MS: u32 = 45_000;

/// Overall deadline (milliseconds) for one carousel resolution (probe core start +
/// fast path + full run). On expiry the connect proceeds with the stored
/// last-good overlay, else the profile as-is. Must stay below
/// [`CONNECT_IPC_TIMEOUT_MS`] so the IPC call outlives it.
pub const CONNECT_RESOLVE_DEADLINE_MS: u16 = 35_000;

const _: () = assert!(CONNECT_RESOLVE_DEADLINE_MS < CONNECT_IPC_TIMEOUT_MS);
