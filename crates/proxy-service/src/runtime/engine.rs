//! Xray process spawn helpers. Lifecycle policy lives in [`crate::runtime::supervisor`].

use std::path::{Path, PathBuf};
use std::time::Duration;

use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio::process::{Child, Command as AsyncCommand};
use tokio::sync::{oneshot, watch};
use tokio::time;

use crate::runtime::xray_resolver::{format_not_found_message, resolve, XrayBinResolution};

#[cfg(windows)]
mod windows_job {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_ALL_ACCESS};

    pub struct KillOnCloseJob {
        handle: HANDLE,
    }

    // SAFETY: the job handle is a kernel object handle owned exclusively by this
    // struct and closed exactly once in `Drop`; Win32 job-object APIs are thread-safe.
    unsafe impl Send for KillOnCloseJob {}
    // SAFETY: see `Send`; all methods take `&self` and only call thread-safe Win32 APIs.
    unsafe impl Sync for KillOnCloseJob {}

    impl KillOnCloseJob {
        pub fn new() -> Result<Self, windows::core::Error> {
            let handle = unsafe { CreateJobObjectW(None, None)? };
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            unsafe {
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    std::ptr::addr_of!(info).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )?;
            }
            Ok(Self { handle })
        }

        pub fn assign_pid(&self, pid: u32) -> Result<(), windows::core::Error> {
            let process = unsafe { OpenProcess(PROCESS_ALL_ACCESS, false, pid)? };
            let result = unsafe { AssignProcessToJobObject(self.handle, process) };
            let _ = unsafe { CloseHandle(process) };
            result
        }
    }

    impl Drop for KillOnCloseJob {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(windows)]
use windows_job::KillOnCloseJob;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("{message}")]
    XrayNotFound { message: String },

    #[error("failed to spawn xray at {path}: {source}")]
    Spawn {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to stop xray process: {0}")]
    Kill(#[source] std::io::Error),

    #[error("failed while waiting for xray to exit: {0}")]
    Wait(#[source] std::io::Error),

    #[error("failed to send the ephemeral Xray config")]
    ConfigInput(#[source] std::io::Error),

    #[error("xray config validation failed: {stderr}")]
    ValidationFailed { stderr: String },

    #[error("failed to run xray config test: {0}")]
    ValidateCommand(#[from] ValidateCommandError),
}

#[derive(Debug, Error)]
pub enum ValidateCommandError {
    #[error("{message}")]
    XrayNotFound { message: String },

    #[error("failed to execute xray config test: {0}")]
    Io(#[source] std::io::Error),
}

struct ChildWatch {
    pid: Option<u32>,
    kill_tx: Option<oneshot::Sender<()>>,
    exit_rx: watch::Receiver<Option<Option<i32>>>,
}

/// Manages a single Xray child process bound to one on-disk config file.
pub struct XrayEngine {
    resolution: XrayBinResolution,
    xray_bin: PathBuf,
    config_path: PathBuf,
    cached_version: Option<String>,
    watch: Option<ChildWatch>,
    /// Keeps `subscribe_exit` pending while no child exists (no dropped sender).
    idle_exit_tx: watch::Sender<Option<Option<i32>>>,
    #[cfg(windows)]
    job: Option<KillOnCloseJob>,
}

impl XrayEngine {
    pub fn from_resolved(resolution: XrayBinResolution, config_path: PathBuf) -> Self {
        let xray_bin = resolution.path.clone();
        let cached_version = if resolution.found {
            detect_version_blocking(&xray_bin)
        } else {
            None
        };
        let (idle_exit_tx, _) = watch::channel(None);
        Self {
            resolution,
            xray_bin,
            config_path,
            cached_version,
            watch: None,
            idle_exit_tx,
            #[cfg(windows)]
            job: None,
        }
    }

    pub fn from_default_resolution(config_path: PathBuf) -> Self {
        Self::from_resolved(resolve(), config_path)
    }

    /// Convenience constructor for tests with a known binary path.
    pub fn new(xray_bin: PathBuf, config_path: PathBuf) -> Self {
        use crate::runtime::xray_resolver::XrayBinSource;
        Self::from_resolved(
            XrayBinResolution {
                path: xray_bin,
                source: XrayBinSource::DevPath,
                searched: vec![],
                found: true,
            },
            config_path,
        )
    }

    pub fn resolution(&self) -> &XrayBinResolution {
        &self.resolution
    }

    /// Resolves the Xray binary path using production bundle layout, build artifacts, and dev fallbacks.
    pub fn resolve_xray_bin() -> PathBuf {
        resolve().path
    }

    /// Full resolution trace for diagnostics and tests.
    pub fn resolve_xray_bin_detailed() -> XrayBinResolution {
        resolve()
    }

    /// Cached `xray version` captured once at resolve time.
    pub fn cached_version(&self) -> Option<&str> {
        self.cached_version.as_deref()
    }

    pub fn subscribe_exit(&self) -> watch::Receiver<Option<Option<i32>>> {
        match &self.watch {
            Some(watch) => watch.exit_rx.clone(),
            None => self.idle_exit_tx.subscribe(),
        }
    }

    /// A child watch exists (running or exited-but-not-reaped).
    pub fn has_child_watch(&self) -> bool {
        self.watch.is_some()
    }

    /// OS pid of the supervised child, if a watch is still held.
    pub fn child_pid(&self) -> Option<u32> {
        self.watch.as_ref().and_then(|watch| watch.pid)
    }

    /// Drops a finished child watch so the actor can resubscribe to the idle sender.
    pub fn reap_if_exited(&mut self) {
        let exited = self
            .watch
            .as_ref()
            .is_some_and(|watch| watch.exit_rx.borrow().is_some());
        if exited {
            self.watch = None;
        }
    }

    /// Drops the child watch unconditionally (sender closed without a recorded exit).
    pub(crate) fn drop_child_watch(&mut self) {
        self.watch = None;
    }

    pub async fn start(&mut self) -> Result<(), EngineError> {
        self.start_with_config(None).await
    }

    /// Sends an ephemeral config on stdin, leaving the saved direct config intact.
    pub(crate) async fn start_inline(&mut self, config: &[u8]) -> Result<(), EngineError> {
        self.start_with_config(Some(config)).await
    }

    async fn start_with_config(&mut self, config: Option<&[u8]>) -> Result<(), EngineError> {
        if self.is_running() {
            return Ok(());
        }

        let mut command = AsyncCommand::new(&self.xray_bin);
        command.arg("run");
        if config.is_some() {
            command
                .args(["-format=json", "-c", "stdin:"])
                .stdin(std::process::Stdio::piped());
        } else {
            command.arg("-c").arg(&self.config_path);
        }
        command
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);

        #[cfg(unix)]
        {
            command.process_group(0);
        }

        let mut child = command.spawn().map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                EngineError::XrayNotFound {
                    message: format_not_found_message(&self.resolution),
                }
            } else {
                EngineError::Spawn {
                    path: self.xray_bin.clone(),
                    source,
                }
            }
        })?;

        if let Some(config) = config {
            let mut input = child.stdin.take().ok_or_else(|| {
                EngineError::ConfigInput(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
            })?;
            input
                .write_all(config)
                .await
                .map_err(EngineError::ConfigInput)?;
        }

        #[cfg(windows)]
        {
            if self.job.is_none() {
                self.job = KillOnCloseJob::new().ok();
            }
            if let Some(job) = self.job.as_ref() {
                if let Some(pid) = child.id() {
                    let _ = job.assign_pid(pid);
                }
            }
        }

        self.watch = Some(spawn_child_watch(child));
        Ok(())
    }

    pub async fn stop(&mut self) -> Result<(), EngineError> {
        let Some(mut watch) = self.watch.take() else {
            return Ok(());
        };

        if let Some(kill_tx) = watch.kill_tx.take() {
            let _ = kill_tx.send(());
        }

        let _ = tokio::time::timeout(Duration::from_secs(2), watch.exit_rx.changed()).await;
        Ok(())
    }

    pub async fn restart(&mut self) -> Result<(), EngineError> {
        self.stop().await?;
        self.start().await
    }

    pub fn xray_bin(&self) -> &Path {
        &self.xray_bin
    }

    /// Runs `xray version` synchronously and returns the first stdout line, trimmed.
    pub fn detect_version(xray_bin: &Path) -> Option<String> {
        detect_version_blocking(xray_bin)
    }

    pub fn is_running(&self) -> bool {
        let Some(watch) = self.watch.as_ref() else {
            return false;
        };
        watch.exit_rx.borrow().is_none()
    }

    /// Last observed child exit code after the wait task reaped the process.
    pub fn last_exit_code(&self) -> Option<i32> {
        self.watch
            .as_ref()
            .and_then(|watch| watch.exit_rx.borrow().flatten())
    }

    pub async fn is_listening(&self, port: u16) -> bool {
        let addr = format!("{}:{port}", proxy_core::consts::net::LOOPBACK_HOST);
        matches!(
            time::timeout(Duration::from_millis(200), TcpStream::connect(&addr)).await,
            Ok(Ok(_))
        )
    }

    pub fn validate_config(&self, path: &Path) -> Result<(), EngineError> {
        validate_config_blocking(&self.xray_bin, path, &self.resolution)
    }

    /// Same as [`Self::validate_config`] but does not block the async runtime.
    pub async fn validate_config_async(&self, path: PathBuf) -> Result<(), EngineError> {
        let xray_bin = self.xray_bin.clone();
        let resolution = self.resolution.clone();
        tokio::task::spawn_blocking(move || validate_config_blocking(&xray_bin, &path, &resolution))
            .await
            .unwrap_or_else(|error| {
                Err(EngineError::Spawn {
                    path: PathBuf::from("xray-validate"),
                    source: std::io::Error::other(format!("validate worker failed: {error}")),
                })
            })
    }
}

fn validate_config_blocking(
    xray_bin: &Path,
    path: &Path,
    resolution: &XrayBinResolution,
) -> Result<(), EngineError> {
    let output = run_validate_command(xray_bin, path, resolution)?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(EngineError::ValidationFailed { stderr })
    }
}

fn detect_version_blocking(xray_bin: &Path) -> Option<String> {
    let output = std::process::Command::new(xray_bin)
        .arg("version")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
}

fn spawn_child_watch(mut child: Child) -> ChildWatch {
    let pid = child.id();
    let (kill_tx, kill_rx) = oneshot::channel();
    let (exit_tx, exit_rx) = watch::channel(None);

    tokio::spawn(async move {
        let code = tokio::select! {
            status = child.wait() => status.ok().and_then(|status| status.code()),
            _ = kill_rx => {
                kill_process_tree(&mut child);
                let _ = child.start_kill();
                child.wait().await.ok().and_then(|status| status.code())
            }
        };
        let _ = exit_tx.send(Some(code));
    });

    ChildWatch {
        pid,
        kill_tx: Some(kill_tx),
        exit_rx,
    }
}

fn kill_process_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        if let Some(pid) = child.id() {
            unsafe {
                libc::killpg(pid as i32, libc::SIGTERM);
            }
        }
    }
    let _ = child;
}

pub(crate) fn run_validate_command(
    xray_bin: &Path,
    config_path: &Path,
    resolution: &XrayBinResolution,
) -> Result<std::process::Output, ValidateCommandError> {
    // A tun config must never reach `xray run -test` (it creates a utun device).
    let view = validation_view_file(config_path).map_err(ValidateCommandError::Io)?;
    let target = view.as_deref().unwrap_or(config_path);
    let result = std::process::Command::new(xray_bin)
        .args(["run", "-test", "-c"])
        .arg(target)
        .output()
        .map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                ValidateCommandError::XrayNotFound {
                    message: format_not_found_message(resolution),
                }
            } else {
                ValidateCommandError::Io(source)
            }
        });
    if let Some(view) = view {
        let _ = std::fs::remove_file(view);
    }
    result
}

/// When `config_path` holds a tun inbound, writes the tun-free validation view next
/// to it (0600) and returns its path; `None` means the file can be tested as-is.
fn validation_view_file(config_path: &Path) -> std::io::Result<Option<PathBuf>> {
    let Ok(raw) = std::fs::read_to_string(config_path) else {
        return Ok(None);
    };
    let Ok(config) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok(None);
    };
    if !proxy_core::xray::config::has_tun_inbound(&config) {
        return Ok(None);
    }
    let view = proxy_core::xray::config::validation_view(&config);
    let name = config_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("xray-config.json");
    let view_path = config_path.with_file_name(format!(".{name}.validate.json"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&view_path)?;
    std::io::Write::write_all(&mut file, serde_json::to_string(&view)?.as_bytes())?;
    Ok(Some(view_path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn mock_xray_bin() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/fixtures/mock-xray.sh")
    }

    #[test]
    fn validate_config_missing_xray_returns_clear_error() {
        let engine = XrayEngine::new(
            PathBuf::from("/nonexistent/xray-binary-for-test"),
            PathBuf::from("/tmp/xray-config.json"),
        );
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.json");
        fs::write(&config_path, r#"{"log":{}}"#).expect("write config");

        let error = engine
            .validate_config(&config_path)
            .expect_err("missing xray should fail");

        assert!(
            matches!(
                error,
                EngineError::ValidateCommand(ValidateCommandError::XrayNotFound { .. })
            ),
            "unexpected error: {error}"
        );
        assert!(error.to_string().contains("FRACTURE_XRAY"));
    }

    #[cfg(unix)]
    #[test]
    fn validate_config_uses_mock_xray_for_success() {
        let mock = mock_xray_bin();
        if !mock.is_file() {
            panic!("missing fixture: {}", mock.display());
        }

        let engine = XrayEngine::new(mock, PathBuf::from("/tmp/xray-config.json"));
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.json");
        fs::write(&config_path, r#"{"log":{}}"#).expect("write config");

        engine
            .validate_config(&config_path)
            .expect("mock xray should accept config");
    }

    #[cfg(unix)]
    #[test]
    fn validate_never_hands_a_tun_inbound_to_xray_test() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let xray = dir.path().join("recording-xray.sh");
        fs::write(
            &xray,
            "#!/bin/sh\nset -eu\n\
             test \"$1 $2 $3\" = 'run -test -c'\n\
             cp \"$4\" \"$(dirname \"$0\")/validated.json\"\n",
        )
        .expect("write fake xray");
        fs::set_permissions(&xray, fs::Permissions::from_mode(0o755)).expect("chmod");
        let config_path = dir.path().join("config.json");
        let config = serde_json::json!({
            "inbounds": [
                {"tag": "tun-in", "protocol": "tun"},
                {"tag": "mixed-in", "protocol": "mixed"}
            ]
        });
        fs::write(&config_path, config.to_string()).expect("write config");

        let engine = XrayEngine::new(xray, PathBuf::from("/tmp/xray-config.json"));
        engine
            .validate_config(&config_path)
            .expect("tun inbound must be stripped before xray -test");

        let observed = dir.path().join("validated.json");
        let tested: serde_json::Value =
            serde_json::from_slice(&fs::read(&observed).expect("Xray was invoked")).unwrap();
        let original: serde_json::Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(
            tested["inbounds"],
            serde_json::json!([{ "tag": "mixed-in", "protocol": "mixed" }])
        );
        assert_eq!(original, config);
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            3,
            "view file must be removed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn detect_version_reads_first_stdout_line() {
        let mock = mock_xray_bin();
        if !mock.is_file() {
            panic!("missing fixture: {}", mock.display());
        }

        let version = XrayEngine::detect_version(&mock).expect("mock version");
        assert_eq!(version, "Xray 25.1.1 (Mock)");
    }

    #[cfg(unix)]
    #[test]
    fn detect_version_is_cached_at_construction() {
        let mock = mock_xray_bin();
        if !mock.is_file() {
            panic!("missing fixture: {}", mock.display());
        }
        let engine = XrayEngine::new(mock, PathBuf::from("/tmp/xray-config.json"));
        assert_eq!(engine.cached_version(), Some("Xray 25.1.1 (Mock)"));
    }

    #[test]
    fn detect_version_returns_none_for_missing_binary() {
        assert!(
            XrayEngine::detect_version(Path::new("/nonexistent/xray-binary-for-test")).is_none()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn start_and_stop_with_mock_xray() {
        let mock = mock_xray_bin();
        if !mock.is_file() {
            panic!("missing fixture: {}", mock.display());
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.json");
        fs::write(&config_path, r#"{"log":{}}"#).expect("write config");

        let mut engine = XrayEngine::new(mock, config_path);
        engine.start().await.expect("start mock xray");
        assert!(engine.is_running());

        engine.stop().await.expect("stop mock xray");
        assert!(!engine.is_running());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn is_running_reaps_child_that_exited_immediately() {
        let dir = tempfile::tempdir().expect("tempdir");
        let exiting_xray = dir.path().join("exiting-xray.sh");
        fs::write(&exiting_xray, "#!/bin/sh\nexit 0\n").expect("write mock");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exiting_xray, fs::Permissions::from_mode(0o755)).expect("chmod");
        }

        let config_path = dir.path().join("config.json");
        fs::write(&config_path, r#"{"log":{}}"#).expect("write config");

        let mut engine = XrayEngine::new(exiting_xray, config_path);
        engine.start().await.expect("start exiting mock");
        tokio::time::sleep(Duration::from_millis(80)).await;

        assert!(!engine.is_running());
    }
}
