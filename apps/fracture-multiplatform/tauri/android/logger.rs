//! Routes Rust `log::` records to logcat (tag `fracture`, info and above).

/// Logcat tag for all Rust-side records.
pub const LOGCAT_TAG: &str = "fracture";

/// Installs the logcat logger; idempotent. No-op outside Android.
pub fn init() {
    #[cfg(target_os = "android")]
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag(LOGCAT_TAG),
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn logcat_tag_is_stable() {
        assert_eq!(super::LOGCAT_TAG, "fracture");
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn init_leaves_the_host_logger_unchanged() {
        let logger = log::logger();
        let level = log::max_level();

        super::init();

        assert!(std::ptr::eq(log::logger(), logger));
        assert_eq!(log::max_level(), level);
    }

    #[cfg(target_os = "android")]
    #[test]
    fn repeated_init_keeps_the_android_logger_and_info_filter() {
        super::init();
        let logger = log::logger();

        super::init();

        assert!(std::ptr::eq(log::logger(), logger));
        assert_eq!(log::max_level(), log::LevelFilter::Info);
    }
}
