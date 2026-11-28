use std::path::PathBuf;
use std::{env, io};

use proxy_core::consts::service::PRODUCT_DIR_UNIX;
use proxy_core::state::desktop_proxy::{DesktopProxyCommand, DesktopProxyResult};
use proxy_ipc::desktop_proxy::DesktopProxyClient;
use proxy_ipc::{paths, IpcError};
use proxy_os::{GnomeProxySession, OsProxyError};
use thiserror::Error;
use tokio::runtime::{Builder, Runtime};
use tokio::signal::unix::{signal, SignalKind};

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("run this process in the unprivileged desktop session")]
    Privileged,
    #[error("could not determine the user state directory")]
    StateDirectory,
    #[error("user proxy settings: {0}")]
    Settings(#[from] OsProxyError),
    #[error("service connection: {0}")]
    Ipc(#[from] IpcError),
    #[error("session runtime: {0}")]
    Io(#[from] io::Error),
}

pub fn run() -> Result<(), SessionError> {
    if unsafe { libc::geteuid() } == 0 {
        return Err(SessionError::Privileged);
    }
    if !env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| {
        desktop
            .split(':')
            .any(|name| name.eq_ignore_ascii_case("gnome"))
    }) {
        return Ok(());
    }

    let runtime = Builder::new_current_thread().enable_all().build()?;
    let mut settings = GnomeProxySession::open(&state_dir().ok_or(SessionError::StateDirectory)?)?;
    settings.restore()?;
    settings.check_writable()?;

    let result = serve(&runtime, &mut settings);
    // EOF, partial or invalid frames, and SIGTERM all drop the control connection.
    // The same recovery journal handles processes interrupted before this point.
    settings.restore()?;
    result
}

fn serve(runtime: &Runtime, settings: &mut GnomeProxySession) -> Result<(), SessionError> {
    let (mut terminate, mut interrupt) = runtime.block_on(async {
        Ok::<_, io::Error>((
            signal(SignalKind::terminate())?,
            signal(SignalKind::interrupt())?,
        ))
    })?;
    let mut connection =
        runtime.block_on(async { DesktopProxyClient::connect_to(paths::ipc_endpoint()).await })?;
    loop {
        // Keep synchronous GSettings operations on this thread between IPC exchanges.
        let command = runtime.block_on(async {
            tokio::select! {
                biased;
                _ = terminate.recv() => Ok(None),
                _ = interrupt.recv() => Ok(None),
                command = connection.next_command() => command.map(Some),
            }
        })?;
        let Some(command) = command else {
            return Ok(());
        };
        let result = match command {
            DesktopProxyCommand::Apply { port, bypass } => settings
                .apply(port, &bypass)
                .map(|()| DesktopProxyResult::Applied),
            DesktopProxyCommand::Restore => {
                settings.restore().map(|_| DesktopProxyResult::Restored)
            }
        };
        let response = result.unwrap_or_else(|error| {
            eprintln!("fracture-proxy-session: {error}");
            DesktopProxyResult::Failed
        });
        runtime.block_on(connection.reply(response))?;
    }
}

fn state_dir() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let base = base.or_else(|| {
        env::home_dir()
            .filter(|p| p.is_absolute())
            .map(|p| p.join(".local/state"))
    });
    base.map(|p| p.join(PRODUCT_DIR_UNIX))
}
