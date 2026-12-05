mod page;
mod server;
#[cfg(test)]
mod tests;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tokio::net::{TcpListener, UdpSocket};
use tokio::task::JoinHandle;
use uuid::Uuid;

const TTL: Duration = Duration::from_secs(5 * 60);
const RECEIVED_EVENT: &str = "tv-pairing-received";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TvPairingMode {
    Subscription,
    VkAuth,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct TvPairingSession {
    pair_url: String,
    lan_ip: String,
    port: u16,
    pairing_code: String,
    mode: TvPairingMode,
    expires_at_unix: i64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "snake_case")]
struct TvPairingReceivedPayload {
    mode: TvPairingMode,
    payload_kind: String,
    value: String,
}

struct ActiveSession {
    id: Uuid,
    view: TvPairingSession,
    task: JoinHandle<()>,
}

impl Drop for ActiveSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}

static ACTIVE: Mutex<Option<ActiveSession>> = Mutex::new(None);

#[tauri::command]
pub async fn start_tv_pairing(
    app: AppHandle,
    mode: TvPairingMode,
) -> Result<TvPairingSession, String> {
    let lan_ip = lan_address(&app).await;
    let listener = TcpListener::bind("0.0.0.0:0")
        .await
        .map_err(|error| format!("Could not start LAN pairing: {error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let id = Uuid::new_v4();
    let token = id.simple().to_string();
    let random = Uuid::new_v4();
    let code =
        u32::from_be_bytes(random.as_bytes()[..4].try_into().expect("four UUID bytes")) % 1_000_000;
    let pairing_code = format!("{:03}-{:03}", code / 1_000, code % 1_000);
    let view = TvPairingSession {
        pair_url: format!("http://{lan_ip}:{port}/pair?t={token}"),
        lan_ip: lan_ip.to_string(),
        port,
        pairing_code: pairing_code.clone(),
        mode,
        expires_at_unix: (chrono::Utc::now() + chrono::Duration::seconds(TTL.as_secs() as i64))
            .timestamp(),
    };
    let mut active = ACTIVE.lock().map_err(|_| "Pairing session unavailable")?;
    let task = tokio::spawn(server::serve(
        listener,
        server::Credentials {
            token,
            code: pairing_code,
            mode,
            code_attempts: Default::default(),
        },
        TTL,
        move |payload| {
            let Ok(active) = ACTIVE.lock() else {
                return false;
            };
            active.as_ref().is_some_and(|current| current.id == id)
                && app.emit(RECEIVED_EVENT, payload).is_ok()
        },
    ));
    *active = Some(ActiveSession {
        id,
        view: view.clone(),
        task,
    });
    Ok(view)
}

#[tauri::command]
pub fn stop_tv_pairing() -> Result<(), String> {
    ACTIVE
        .lock()
        .map_err(|_| "Pairing session unavailable")?
        .take();
    Ok(())
}

#[tauri::command]
pub fn get_tv_pairing_status() -> Result<Option<TvPairingSession>, String> {
    let mut active = ACTIVE.lock().map_err(|_| "Pairing session unavailable")?;
    if active
        .as_ref()
        .is_some_and(|session| session.task.is_finished())
    {
        active.take();
    }
    Ok(active.as_ref().map(|session| session.view.clone()))
}

// Connecting an unbound UDP socket selects a source address without sending a packet.
async fn lan_address(app: &AppHandle) -> Ipv4Addr {
    let routed = routed_ipv4().await;
    platform_lan_address(app, routed)
        .await
        .unwrap_or(Ipv4Addr::LOCALHOST)
}

async fn routed_ipv4() -> Option<Ipv4Addr> {
    let probe = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    probe.connect("192.0.2.1:80").await.ok()?;
    match probe.local_addr().ok()? {
        SocketAddr::V4(addr) if !addr.ip().is_loopback() && !addr.ip().is_unspecified() => {
            Some(*addr.ip())
        }
        _ => None,
    }
}

#[cfg(target_os = "android")]
async fn platform_lan_address(app: &AppHandle, routed: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || crate::android::settings_plugin::get_lan_ipv4(&app))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(routed)
}

#[cfg(all(unix, desktop))]
async fn platform_lan_address(_: &AppHandle, routed: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    tokio::task::spawn_blocking(move || {
        let mut first = std::ptr::null_mut();
        // getifaddrs supplies a linked list valid until freeifaddrs below.
        if unsafe { libc::getifaddrs(&mut first) } != 0 {
            return routed;
        }
        let mut next = first;
        let mut candidate = None;
        while !next.is_null() {
            // Only dereference the address after checking the family and pointer.
            let interface = unsafe { &*next };
            next = interface.ifa_next;
            let flags = interface.ifa_flags as libc::c_uint;
            if interface.ifa_addr.is_null()
                || flags & libc::IFF_UP as u32 == 0
                || flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) as u32 != 0
            {
                continue;
            }
            if unsafe { (*interface.ifa_addr).sa_family } as libc::c_int != libc::AF_INET {
                continue;
            }
            let address = unsafe { &*interface.ifa_addr.cast::<libc::sockaddr_in>() };
            let address = Ipv4Addr::from(address.sin_addr.s_addr.to_ne_bytes());
            if Some(address) == routed {
                candidate = routed;
                break;
            }
            if candidate.is_none() || address.is_private() {
                candidate = Some(address);
            }
        }
        unsafe { libc::freeifaddrs(first) };
        candidate
    })
    .await
    .unwrap_or(routed)
}

#[cfg(target_os = "windows")]
async fn platform_lan_address(_: &AppHandle, routed: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    if routed.is_some() {
        return routed;
    }
    let mut command = tokio::process::Command::new("powershell.exe");
    command.creation_flags(0x08000000).args([
        "-NoProfile", "-NonInteractive", "-Command",
        "(Get-NetIPAddress -AddressFamily IPv4 -AddressState Preferred | Where-Object { $_.IPAddress -notlike '127.*' } | Select-Object -First 1).IPAddress",
    ]).kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(3), command.output())
        .await
        .ok()?
        .ok()?;
    std::str::from_utf8(&output.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[cfg(target_os = "ios")]
async fn platform_lan_address(_: &AppHandle, routed: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    routed
}
