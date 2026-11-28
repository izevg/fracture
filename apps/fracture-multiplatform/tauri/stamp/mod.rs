//! Release stage-stamp check (pure logic).
//!
//! Shared with `build.rs` via `#[path]` (build scripts cannot depend on the crate) and
//! unit-tested through `tauri/lib.rs` under `#[cfg(test)]`.
//!
//! `bundle-staging/STAMP` is one line `"<semver> <40-hex git sha>\n"`, written by
//! `scripts/release/stage/<os>.sh` after installing the staged binaries.

use std::fmt;

#[derive(Debug, PartialEq, Eq)]
pub enum StampError {
    Missing,
    Malformed(String),
    Mismatch { stamp: String, expected: String },
}

impl fmt::Display for StampError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(f, "bundle-staging/STAMP is missing"),
            Self::Malformed(line) => write!(f, "bundle-staging/STAMP is malformed: {line:?}"),
            Self::Mismatch { stamp, expected } => write!(
                f,
                "bundle-staging/STAMP is stale: has \"{stamp}\", expected \"{expected}\""
            ),
        }
    }
}

fn is_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Compare the STAMP file contents (`None` = file absent) with the workspace version and HEAD.
pub fn check_stamp(stamp: Option<&str>, version: &str, head: &str) -> Result<(), StampError> {
    let raw = stamp.ok_or(StampError::Missing)?;
    let line = raw.trim_end_matches('\n');
    let mut parts = line.split(' ');
    let (stamp_version, stamp_sha) = match (parts.next(), parts.next(), parts.next()) {
        (Some(v), Some(s), None) if !v.is_empty() && is_sha(s) => (v, s),
        _ => return Err(StampError::Malformed(line.to_owned())),
    };
    let head = head.trim();
    if stamp_version == version && stamp_sha.eq_ignore_ascii_case(head) {
        Ok(())
    } else {
        Err(StampError::Mismatch {
            stamp: line.to_owned(),
            expected: format!("{version} {head}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba98";

    #[test]
    fn matching_stamp_passes() {
        assert_eq!(
            check_stamp(Some(&format!("1.0.4 {SHA}\n")), "1.0.4", SHA),
            Ok(())
        );
    }

    #[test]
    fn absent_stamp_is_missing() {
        assert_eq!(check_stamp(None, "1.0.4", SHA), Err(StampError::Missing));
    }

    #[test]
    fn stale_sha_or_version_mismatches() {
        let stale_sha = format!("1.0.4 {OTHER}\n");
        assert!(matches!(
            check_stamp(Some(&stale_sha), "1.0.4", SHA),
            Err(StampError::Mismatch { .. })
        ));
        let stale_ver = format!("1.0.3 {SHA}\n");
        assert!(matches!(
            check_stamp(Some(&stale_ver), "1.0.4", SHA),
            Err(StampError::Mismatch { .. })
        ));
    }

    #[test]
    fn malformed_stamp_rejected() {
        for bad in ["", "1.0.4", "1.0.4 short", &format!("1.0.4 {SHA} extra")] {
            assert!(
                matches!(
                    check_stamp(Some(bad), "1.0.4", SHA),
                    Err(StampError::Malformed(_))
                ),
                "{bad:?}"
            );
        }
    }
}
