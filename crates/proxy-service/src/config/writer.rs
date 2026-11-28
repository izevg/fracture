//! Atomic Xray JSON config persistence with validation.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Local;
use serde_json::Value;
use thiserror::Error;

use crate::runtime::engine::{run_validate_command, ValidateCommandError};
use crate::runtime::xray_resolver::XrayBinResolution;

#[derive(Debug, Error)]
pub enum ConfigWriterError {
    #[error("failed to write xray config: {0}")]
    Io(#[from] std::io::Error),

    #[error("failed to serialize xray config JSON: {0}")]
    Serialize(#[from] serde_json::Error),

    #[error("xray config validation failed: {stderr}")]
    ValidationFailed { stderr: String },

    #[error("failed to validate xray config: {0}")]
    Validate(#[from] ValidateCommandError),
}

pub struct ConfigWriter {
    pub config_path: PathBuf,
}

impl ConfigWriter {
    pub fn new(config_path: PathBuf) -> Self {
        Self { config_path }
    }

    pub fn default_xray_config_path(config_dir: &Path) -> PathBuf {
        config_dir.join("xray-config.json")
    }

    /// Writes JSON atomically: temp in same dir, validate with xray `-test`, backup existing, replace.
    pub fn apply_json(
        &self,
        xray_bin: &Path,
        resolution: &XrayBinResolution,
        config: &Value,
    ) -> Result<(), ConfigWriterError> {
        let parent = self
            .config_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));

        fs::create_dir_all(&parent)?;

        let temp_path = parent.join(format!(
            ".{}.tmp.json",
            self.config_path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("xray-config.json")
        ));

        let contents = serde_json::to_string_pretty(config)?;
        write_sensitive_file(&temp_path, &contents)?;

        let validation = run_validate_command(xray_bin, &temp_path, resolution)?;
        if !validation.status.success() {
            let failed_config_path = preserve_failed_config(&parent, &self.config_path, &temp_path);
            let diagnostic = validation_diagnostic(
                validation.status,
                &validation.stdout,
                &validation.stderr,
                failed_config_path.as_deref(),
            );
            return Err(ConfigWriterError::ValidationFailed { stderr: diagnostic });
        }

        if self.config_path.exists() {
            let timestamp = Local::now().format("%Y%m%d_%H%M%S");
            let backup_path =
                PathBuf::from(format!("{}.bak.{}", self.config_path.display(), timestamp));
            fs::rename(&self.config_path, &backup_path)?;
        }

        fs::rename(&temp_path, &self.config_path)?;
        Ok(())
    }

    /// Validates (xray `-test`) and writes on a blocking pool thread.
    pub async fn apply_json_async(
        self,
        xray_bin: PathBuf,
        resolution: XrayBinResolution,
        config: Value,
    ) -> Result<(), ConfigWriterError> {
        tokio::task::spawn_blocking(move || self.apply_json(&xray_bin, &resolution, &config))
            .await
            .unwrap_or_else(|error| {
                Err(ConfigWriterError::Io(std::io::Error::other(format!(
                    "xray validate worker failed: {error}"
                ))))
            })
    }
}

fn write_sensitive_file(path: &Path, contents: &str) -> std::io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }

    Ok(())
}

fn preserve_failed_config(parent: &Path, config_path: &Path, temp_path: &Path) -> Option<PathBuf> {
    let timestamp = Local::now().format("%Y%m%d_%H%M%S");
    let config_name = config_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("xray-config.json");
    let failed_path = parent.join(format!(".{config_name}.failed.{timestamp}.json"));

    match fs::rename(temp_path, &failed_path) {
        Ok(()) => Some(failed_path),
        Err(_) => {
            let _ = fs::remove_file(temp_path);
            None
        }
    }
}

fn validation_diagnostic(
    status: std::process::ExitStatus,
    stdout: &[u8],
    stderr: &[u8],
    failed_config_path: Option<&Path>,
) -> String {
    let stdout = String::from_utf8_lossy(stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(stderr).trim().to_string();
    let mut parts = vec![format!("status: {status}")];

    if let Some(path) = failed_config_path {
        parts.push(format!("failed_config: {}", path.display()));
    }
    if !stdout.is_empty() {
        parts.push(format!("stdout:\n{stdout}"));
    }
    if !stderr.is_empty() {
        parts.push(format!("stderr:\n{stderr}"));
    }
    if stdout.is_empty() && stderr.is_empty() {
        parts.push("xray produced no stdout/stderr".to_string());
    }

    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn mock_xray_bin() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/fixtures/mock-xray.sh")
    }

    fn mock_resolution(path: PathBuf) -> XrayBinResolution {
        use crate::runtime::xray_resolver::XrayBinSource;
        XrayBinResolution {
            path,
            source: XrayBinSource::DevPath,
            searched: vec![],
            found: true,
        }
    }

    #[cfg(unix)]
    #[test]
    fn apply_json_writes_config_with_mock_xray() {
        let mock = mock_xray_bin();
        if !mock.is_file() {
            panic!("missing fixture: {}", mock.display());
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("xray-config.json");
        let writer = ConfigWriter::new(config_path.clone());
        let config = json!({ "log": {}, "inbounds": [] });

        writer
            .apply_json(&mock, &mock_resolution(mock.clone()), &config)
            .expect("first apply should succeed");

        let written = fs::read_to_string(&config_path).expect("read config");
        let parsed: Value = serde_json::from_str(&written).expect("parse config");
        assert_eq!(parsed, config);
        assert_sensitive_permissions(&config_path);
        assert!(!config_path
            .with_extension("json.bak.20200101_000000")
            .exists());
    }

    #[cfg(unix)]
    #[test]
    fn apply_json_creates_backup_on_second_apply() {
        let mock = mock_xray_bin();
        if !mock.is_file() {
            panic!("missing fixture: {}", mock.display());
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("xray-config.json");
        let writer = ConfigWriter::new(config_path.clone());

        let first = json!({ "log": {}, "version": 1 });
        let second = json!({ "log": {}, "version": 2 });

        writer
            .apply_json(&mock, &mock_resolution(mock.clone()), &first)
            .expect("first apply");
        writer
            .apply_json(&mock, &mock_resolution(mock.clone()), &second)
            .expect("second apply");

        let backups: Vec<_> = fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("xray-config.json.bak."))
            })
            .collect();

        assert_eq!(backups.len(), 1, "expected one backup file");

        let written = fs::read_to_string(&config_path).expect("read config");
        let parsed: Value = serde_json::from_str(&written).expect("parse config");
        assert_eq!(parsed, second);

        let backup = fs::read_to_string(&backups[0]).expect("read backup");
        let backup_parsed: Value = serde_json::from_str(&backup).expect("parse backup");
        assert_eq!(backup_parsed, first);
    }

    #[cfg(unix)]
    #[test]
    fn apply_json_validates_temp_file_with_json_extension() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("xray-config.json");
        let writer = ConfigWriter::new(config_path.clone());

        let extension_check_bin = dir.path().join("extension-check-xray.sh");
        fs::write(
            &extension_check_bin,
            "#!/bin/sh\ncase \"$4\" in *.json) exit 0 ;; *) echo bad-extension: \"$4\"; exit 23 ;; esac\n",
        )
        .expect("write mock");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&extension_check_bin, fs::Permissions::from_mode(0o755))
                .expect("chmod");
        }

        writer
            .apply_json(
                &extension_check_bin,
                &mock_resolution(extension_check_bin.clone()),
                &json!({ "log": {} }),
            )
            .expect("xray should be able to infer JSON format from temp path");

        assert!(config_path.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn apply_json_keeps_existing_config_on_validation_failure() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("xray-config.json");
        let writer = ConfigWriter::new(config_path.clone());
        let existing = json!({ "log": {}, "version": "keep-me" });

        fs::write(
            &config_path,
            serde_json::to_string_pretty(&existing).expect("serialize"),
        )
        .expect("seed config");

        let failing_bin = dir.path().join("failing-xray.sh");
        fs::write(
            &failing_bin,
            "#!/bin/sh\nif [ \"$2\" = \"-test\" ]; then echo validator-stdout; echo validator-stderr >&2; exit 23; fi\nexit 0\n",
        )
        .expect("write mock");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&failing_bin, fs::Permissions::from_mode(0o755)).expect("chmod");
        }

        let error = writer
            .apply_json(
                &failing_bin,
                &mock_resolution(failing_bin.clone()),
                &json!({ "version": "new" }),
            )
            .expect_err("validation should fail");

        let ConfigWriterError::ValidationFailed { stderr } = error else {
            panic!("unexpected error");
        };
        assert!(stderr.contains("status: exit status: 23"));
        assert!(stderr.contains("stdout:\nvalidator-stdout"));
        assert!(stderr.contains("stderr:\nvalidator-stderr"));
        assert!(stderr.contains("failed_config:"));

        let failed_configs: Vec<_> = fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(".xray-config.json.failed."))
            })
            .collect();
        assert_eq!(failed_configs.len(), 1, "expected one failed config");
        assert_sensitive_permissions(&failed_configs[0]);

        let kept = fs::read_to_string(&config_path).expect("read kept config");
        let kept_parsed: Value = serde_json::from_str(&kept).expect("parse kept config");
        assert_eq!(kept_parsed, existing);
    }

    #[test]
    fn default_xray_config_path_joins_filename() {
        let dir = PathBuf::from("/tmp/fracture");
        assert_eq!(
            ConfigWriter::default_xray_config_path(&dir),
            PathBuf::from("/tmp/fracture/xray-config.json")
        );
    }

    #[cfg(unix)]
    fn assert_sensitive_permissions(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[cfg(not(unix))]
    fn assert_sensitive_permissions(_path: &Path) {}
}
