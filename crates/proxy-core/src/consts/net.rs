//! Network constants: ports, hosts and Xray inbound tags.

/// Default local mixed (HTTP+SOCKS) inbound port. Read by the service, OS
/// proxy adapters, Tauri shell, TS UI defaults and the Android VPN service.
pub const DEFAULT_MIXED_PORT: u16 = 12_334;

/// Loopback host the mixed inbound and metrics endpoint bind to. Read by the
/// config builder and the OS proxy adapters.
pub const LOOPBACK_HOST: &str = "127.0.0.1";

/// Offset from the mixed/TUN inbound port to the Xray metrics listen port.
/// Read by `xray_config::metrics_listen_port`.
pub const METRICS_PORT_OFFSET: u16 = 101;

/// Stats/routing tag of the desktop mixed (system proxy) inbound.
pub const MIXED_INBOUND_TAG: &str = "mixed-in";

/// Stats/routing tag of every tun inbound (Android and desktop). Read by the
/// config builder, and the Tauri Android bridge.
pub const TUNNEL_INBOUND_TAG: &str = "tun-in";

/// Tag of the Xray metrics inbound/endpoint block.
pub const METRICS_INBOUND_TAG: &str = "fracture-metrics";

pub const DIRECT_PATH_LABEL: &str = "Direct";
pub const ICE_SIGNALING_LABEL: &str = "Сигнальный канал ICE";
pub const WEBRTC_SIGNALING_LABEL: &str = "Сигнальный канал WebRTC";

/// Small probe target 1: Cloudflare trace; expects HTTP 200. canon.connect-carousel C5.
pub const PROBE_URL_CF_TRACE: &str = "https://1.1.1.1/cdn-cgi/trace";

/// Small probe target 2: Google DNS root; any HTTP status proves reachability
/// (redirects are not followed). canon.connect-carousel C5.
pub const PROBE_URL_GOOGLE_DNS: &str = "https://8.8.8.8/";

/// Small probe target 3: connectivity check; expects HTTP 204. canon.connect-carousel C5.
pub const PROBE_URL_GSTATIC_204: &str = "https://connectivitycheck.gstatic.com/generate_204";

/// Bulk probe target: 256 KiB download. DPI freeze-after-~16KB is invisible to
/// tiny probes, so the whole body must be read. canon.connect-carousel C5.
pub const PROBE_URL_BULK_256K: &str = "https://speed.cloudflare.com/__down?bytes=262144";

/// Bytes the bulk probe must read in full. canon.connect-carousel C5.
pub const PROBE_BULK_MIN_BYTES: u64 = 262_144;

/// Sustained bulk download target (4 MiB) used by `CompareTransportPaths` on
/// fast links so throughput is not capped by cold TLS handshake + 256 KiB RTT.
pub const PROBE_URL_BULK_4M: &str = "https://speed.cloudflare.com/__down?bytes=4194304";

/// Target byte count for the sustained bulk throughput benchmark (4 MiB).
pub const PROBE_BULK_BENCHMARK_BYTES: u64 = 4_194_304;
