//! Single owner of cross-crate and cross-language literals.
//!
//! Every constant that is read by more than one crate or language (service,
//! OS adapters, Tauri shell, TS UI, Kotlin VPN service) lives here. The
//! [`TABLE`] is the source for the generated `consts.ts` and Android
//! `consts.json`; changing a value is one edit here plus regeneration
//! (`cargo test -p proxy-core --features ts`).

pub mod net;
pub mod service;
pub mod updater;

/// Typed value of one table entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConstValue {
    /// Port or other 16-bit numeric.
    U16(u16),
    /// Name, tag, label or path.
    Str(&'static str),
}

/// Cross-language constants, SCREAMING_SNAKE names identical in Rust/TS/Kotlin/JSON.
///
/// Adding a constant = add a `pub const` in a submodule and a row here.
pub const TABLE: &[(&str, ConstValue)] = &[
    (
        "DESKTOP_UPDATE_NOTICE_EVENT",
        ConstValue::Str(updater::DESKTOP_UPDATE_NOTICE_EVENT),
    ),
    (
        "DEFAULT_MIXED_PORT",
        ConstValue::U16(net::DEFAULT_MIXED_PORT),
    ),
    ("LOOPBACK_HOST", ConstValue::Str(net::LOOPBACK_HOST)),
    (
        "METRICS_PORT_OFFSET",
        ConstValue::U16(net::METRICS_PORT_OFFSET),
    ),
    ("MIXED_INBOUND_TAG", ConstValue::Str(net::MIXED_INBOUND_TAG)),
    ("DIRECT_PATH_LABEL", ConstValue::Str(net::DIRECT_PATH_LABEL)),
    (
        "ICE_SIGNALING_LABEL",
        ConstValue::Str(net::ICE_SIGNALING_LABEL),
    ),
    (
        "WEBRTC_SIGNALING_LABEL",
        ConstValue::Str(net::WEBRTC_SIGNALING_LABEL),
    ),
    (
        "TUNNEL_INBOUND_TAG",
        ConstValue::Str(net::TUNNEL_INBOUND_TAG),
    ),
    (
        "METRICS_INBOUND_TAG",
        ConstValue::Str(net::METRICS_INBOUND_TAG),
    ),
    ("LAUNCHD_LABEL", ConstValue::Str(service::LAUNCHD_LABEL)),
    (
        "LAUNCHD_PLIST_NAME",
        ConstValue::Str(service::LAUNCHD_PLIST_NAME),
    ),
    (
        "SOCKET_FILE_NAME",
        ConstValue::Str(service::SOCKET_FILE_NAME),
    ),
    (
        "LINUX_SOCKET_PATH",
        ConstValue::Str(service::LINUX_SOCKET_PATH),
    ),
    (
        "UNIX_SOCKET_PATH",
        ConstValue::Str(service::UNIX_SOCKET_PATH),
    ),
    (
        "FALLBACK_SOCKET_PATH",
        ConstValue::Str(service::FALLBACK_SOCKET_PATH),
    ),
    (
        "WINDOWS_PIPE_NAME",
        ConstValue::Str(service::WINDOWS_PIPE_NAME),
    ),
    (
        "PRODUCT_DIR_WINDOWS",
        ConstValue::Str(service::PRODUCT_DIR_WINDOWS),
    ),
    (
        "PRODUCT_DIR_UNIX",
        ConstValue::Str(service::PRODUCT_DIR_UNIX),
    ),
    (
        "CONNECT_IPC_TIMEOUT_MS",
        ConstValue::U16(service::CONNECT_IPC_TIMEOUT_MS),
    ),
    (
        "CONNECT_RESOLVE_DEADLINE_MS",
        ConstValue::U16(service::CONNECT_RESOLVE_DEADLINE_MS),
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn get(name: &str) -> ConstValue {
        TABLE
            .iter()
            .find(|(key, _)| *key == name)
            .unwrap_or_else(|| panic!("{name} missing from TABLE"))
            .1
    }

    #[test]
    fn table_names_are_unique_screaming_snake() {
        let mut seen = std::collections::BTreeSet::new();
        for (name, _) in TABLE {
            assert!(seen.insert(*name), "duplicate {name}");
            assert!(
                name.chars()
                    .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_'),
                "{name} is not SCREAMING_SNAKE"
            );
        }
    }

    #[test]
    fn table_matches_pub_consts() {
        assert_eq!(
            get("DESKTOP_UPDATE_NOTICE_EVENT"),
            ConstValue::Str(updater::DESKTOP_UPDATE_NOTICE_EVENT)
        );
        assert_eq!(
            get("DEFAULT_MIXED_PORT"),
            ConstValue::U16(net::DEFAULT_MIXED_PORT)
        );
        assert_eq!(get("LOOPBACK_HOST"), ConstValue::Str(net::LOOPBACK_HOST));
        assert_eq!(
            get("METRICS_PORT_OFFSET"),
            ConstValue::U16(net::METRICS_PORT_OFFSET)
        );
        assert_eq!(
            get("MIXED_INBOUND_TAG"),
            ConstValue::Str(net::MIXED_INBOUND_TAG)
        );
        assert_eq!(
            get("DIRECT_PATH_LABEL"),
            ConstValue::Str(net::DIRECT_PATH_LABEL)
        );
        assert_eq!(
            get("ICE_SIGNALING_LABEL"),
            ConstValue::Str(net::ICE_SIGNALING_LABEL)
        );
        assert_eq!(
            get("WEBRTC_SIGNALING_LABEL"),
            ConstValue::Str(net::WEBRTC_SIGNALING_LABEL)
        );
        assert_eq!(
            get("TUNNEL_INBOUND_TAG"),
            ConstValue::Str(net::TUNNEL_INBOUND_TAG)
        );
        assert_eq!(
            get("METRICS_INBOUND_TAG"),
            ConstValue::Str(net::METRICS_INBOUND_TAG)
        );
        assert_eq!(
            get("LAUNCHD_LABEL"),
            ConstValue::Str(service::LAUNCHD_LABEL)
        );
        assert_eq!(
            get("LAUNCHD_PLIST_NAME"),
            ConstValue::Str(service::LAUNCHD_PLIST_NAME)
        );
        assert_eq!(
            get("SOCKET_FILE_NAME"),
            ConstValue::Str(service::SOCKET_FILE_NAME)
        );
        assert_eq!(
            get("LINUX_SOCKET_PATH"),
            ConstValue::Str(service::LINUX_SOCKET_PATH)
        );
        assert_eq!(
            get("UNIX_SOCKET_PATH"),
            ConstValue::Str(service::UNIX_SOCKET_PATH)
        );
        assert_eq!(
            get("FALLBACK_SOCKET_PATH"),
            ConstValue::Str(service::FALLBACK_SOCKET_PATH)
        );
        assert_eq!(
            get("WINDOWS_PIPE_NAME"),
            ConstValue::Str(service::WINDOWS_PIPE_NAME)
        );
        assert_eq!(
            get("PRODUCT_DIR_WINDOWS"),
            ConstValue::Str(service::PRODUCT_DIR_WINDOWS)
        );
        assert_eq!(
            get("PRODUCT_DIR_UNIX"),
            ConstValue::Str(service::PRODUCT_DIR_UNIX)
        );
        assert_eq!(
            get("CONNECT_IPC_TIMEOUT_MS"),
            ConstValue::U16(service::CONNECT_IPC_TIMEOUT_MS)
        );
        assert_eq!(
            get("CONNECT_RESOLVE_DEADLINE_MS"),
            ConstValue::U16(service::CONNECT_RESOLVE_DEADLINE_MS)
        );
        const {
            assert!(
                service::CONNECT_RESOLVE_DEADLINE_MS < service::CONNECT_IPC_TIMEOUT_MS,
                "the resolve deadline must expire before the IPC call times out"
            );
        }
        assert_eq!(
            TABLE.len(),
            21,
            "new const must be added to table_matches_pub_consts"
        );
    }

    #[test]
    fn plist_name_derives_from_label() {
        assert_eq!(
            service::LAUNCHD_PLIST_NAME,
            format!("{}.plist", service::LAUNCHD_LABEL)
        );
        assert!(service::UNIX_SOCKET_PATH.ends_with(service::SOCKET_FILE_NAME));
    }
}
