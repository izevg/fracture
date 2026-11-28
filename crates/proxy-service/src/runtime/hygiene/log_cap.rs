//! Size cap for the xray error log, applied before every child start.

use std::io;
use std::path::{Path, PathBuf};

/// Largest `xray-error.log` kept in place; anything bigger is rotated on start.
pub const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;

fn rotated_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

/// Rotates `path` to `path.1` when it exceeds `max_bytes`. A file more than four
/// times over the cap (an already runaway log) is deleted instead of kept.
/// Returns true when the log was rotated or removed. Missing file is fine.
pub fn cap_log_file(path: &Path, max_bytes: u64) -> io::Result<bool> {
    let len = match std::fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if len <= max_bytes {
        return Ok(false);
    }
    let rotated = rotated_path(path);
    match std::fs::remove_file(&rotated) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if len > max_bytes.saturating_mul(4) {
        std::fs::remove_file(path)?;
    } else {
        std::fs::rename(path, &rotated)?;
    }
    Ok(true)
}

/// Async wrapper: the metadata/rename calls run on the blocking pool.
pub async fn cap_xray_error_log(path: PathBuf) {
    let result = tokio::task::spawn_blocking(move || cap_log_file(&path, MAX_LOG_BYTES)).await;
    match result {
        Ok(Ok(true)) => tracing::info!("xray error log exceeded its cap and was rotated"),
        Ok(Ok(false)) => {}
        Ok(Err(error)) => tracing::warn!(error = %error, "xray error log cap failed"),
        Err(_) => tracing::warn!("xray error log cap worker failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_log_is_untouched() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("xray-error.log");
        std::fs::write(&path, vec![b'x'; 10]).expect("write");
        assert!(!cap_log_file(&path, 100).expect("cap"));
        assert_eq!(std::fs::metadata(&path).expect("meta").len(), 10);
    }

    #[test]
    fn missing_log_is_fine() {
        let dir = tempfile::tempdir().expect("dir");
        assert!(!cap_log_file(&dir.path().join("none.log"), 100).expect("cap"));
    }

    #[test]
    fn oversized_log_rotates_and_replaces_old_rotation() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("xray-error.log");
        std::fs::write(&path, vec![b'a'; 150]).expect("write");
        std::fs::write(rotated_path(&path), b"old").expect("old");
        assert!(cap_log_file(&path, 100).expect("cap"));
        assert!(!path.exists());
        assert_eq!(
            std::fs::metadata(rotated_path(&path)).expect("meta").len(),
            150
        );
    }

    #[test]
    fn runaway_log_is_deleted_not_kept() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("xray-error.log");
        std::fs::write(&path, vec![b'a'; 500]).expect("write");
        assert!(cap_log_file(&path, 100).expect("cap"));
        assert!(!path.exists());
        assert!(!rotated_path(&path).exists());
    }
}
