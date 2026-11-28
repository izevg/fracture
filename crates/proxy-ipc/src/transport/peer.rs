//! Peer identity for the tray↔service IPC trust boundary.
//!
//! `PeerIdentity` is resolved from OS credentials and is never sent on the wire.

use std::sync::Arc;

#[cfg(unix)]
use crate::transport::unix::PlatformStream;
#[cfg(windows)]
use crate::transport::windows::PlatformStream;

/// Authenticated identity of one IPC connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIdentity {
    /// Peer uid (Unix) or SID string (Windows).
    pub uid_or_sid: String,
    /// True when the peer is the interactive console / authorized seat user.
    pub is_console_user: bool,
    /// True when the peer is root (Unix) or a BUILTIN\Administrators member.
    pub is_admin: bool,
    /// Windows logon session of the pipe client's token; `None` on Unix.
    pub session_id: Option<u32>,
}

/// Console decision: same account (SID/uid) **and** same logon session.
///
/// Unix has no sessions: both session ids are `None` and only the id is compared.
/// On Windows a second session of the same account (RDP, scheduled task) is not the
/// console; a missing session on exactly one side fails closed.
pub(crate) fn console_identity_matches(
    peer_id: &str,
    peer_session: Option<u32>,
    console_id: Option<&str>,
    console_session: Option<u32>,
) -> bool {
    if console_id != Some(peer_id) {
        return false;
    }
    match (peer_session, console_session) {
        (None, None) => true,
        (Some(peer), Some(console)) => peer == console,
        _ => false,
    }
}

impl PeerIdentity {
    /// Mutating IPC commands require the console user or an administrator.
    pub fn can_mutate(&self) -> bool {
        self.is_console_user || self.is_admin
    }

    /// Re-derives `is_console_user` from the *current* console / group state.
    ///
    /// Called per request so a fast-user-switch revokes an already-open connection.
    /// `is_admin` stays bound to the authenticated peer credentials.
    pub fn reevaluate(&mut self, resolver: &dyn ConsoleUserResolver) {
        if self.uid_or_sid == "unknown" {
            return;
        }
        let by_console = console_identity_matches(
            &self.uid_or_sid,
            self.session_id,
            resolver.console_user_id().as_deref(),
            resolver.console_session_id(),
        );
        let by_group = self
            .uid_or_sid
            .parse::<u32>()
            .map(|uid| resolver.is_socket_group_member(uid))
            .unwrap_or(false);
        self.is_console_user = by_console || by_group;
    }

    /// Fail-closed: drops the console right (admin bit is bound at connect time).
    pub(crate) fn revoke_console(&mut self) {
        self.is_console_user = false;
    }

    /// Privileged identity for in-process tests (duplex streams have no OS peer).
    pub fn privileged_test() -> Self {
        Self {
            uid_or_sid: "test-console".to_string(),
            is_console_user: true,
            is_admin: false,
            session_id: None,
        }
    }

    /// Unprivileged local user for authorization-matrix tests.
    pub fn unprivileged_test() -> Self {
        Self {
            uid_or_sid: "test-other".to_string(),
            is_console_user: false,
            is_admin: false,
            session_id: None,
        }
    }

    /// Fail-closed identity used when OS credentials cannot be resolved.
    pub fn unknown() -> Self {
        Self {
            uid_or_sid: "unknown".to_string(),
            is_console_user: false,
            is_admin: false,
            session_id: None,
        }
    }
}

/// Supplies the interactive console user so tests can mark a peer as "not console".
pub trait ConsoleUserResolver: Send + Sync {
    /// Console / interactive user id (macOS: `/dev/console` owner uid; Windows: session SID).
    fn console_user_id(&self) -> Option<String>;

    /// Windows: the active console logon session id. `None` elsewhere.
    fn console_session_id(&self) -> Option<u32> {
        None
    }

    /// Linux: peer uid is a member of the socket group or the `fracture` group.
    fn is_socket_group_member(&self, uid: u32) -> bool {
        let _ = uid;
        false
    }
}

/// Production resolver: `/dev/console` on macOS, socket/`fracture` group on Linux.
pub struct SystemConsoleUserResolver {
    /// Group id owning the bound socket (unix); `None` where there is no such socket.
    socket_gid: Option<u32>,
}

impl SystemConsoleUserResolver {
    /// Builds a resolver that may consult the bound socket's group (Linux).
    pub fn from_socket_path(path: &str) -> Self {
        Self {
            socket_gid: platform_socket_gid(path),
        }
    }
}

impl ConsoleUserResolver for SystemConsoleUserResolver {
    fn console_user_id(&self) -> Option<String> {
        platform_console_user_id()
    }

    fn console_session_id(&self) -> Option<u32> {
        platform_console_session_id()
    }

    fn is_socket_group_member(&self, uid: u32) -> bool {
        platform_is_socket_group_member(self.socket_gid, uid)
    }
}

#[cfg(unix)]
fn platform_socket_gid(path: &str) -> Option<u32> {
    unix_socket_gid(path)
}

#[cfg(not(unix))]
fn platform_socket_gid(_path: &str) -> Option<u32> {
    None
}

#[cfg(target_os = "macos")]
fn platform_console_user_id() -> Option<String> {
    macos_console_uid().map(|uid| uid.to_string())
}

#[cfg(windows)]
fn platform_console_user_id() -> Option<String> {
    windows_peer::console_sid_string().ok()
}

#[cfg(not(any(target_os = "macos", windows)))]
fn platform_console_user_id() -> Option<String> {
    None
}

#[cfg(windows)]
fn platform_console_session_id() -> Option<u32> {
    windows_peer::console_session_id()
}

#[cfg(not(windows))]
fn platform_console_session_id() -> Option<u32> {
    None
}

#[cfg(target_os = "linux")]
fn platform_is_socket_group_member(socket_gid: Option<u32>, uid: u32) -> bool {
    if let Some(gid) = socket_gid {
        if uid_in_group(uid, gid) {
            return true;
        }
    }
    if let Some(gid) = fracture_group_gid() {
        return uid_in_group(uid, gid);
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn platform_is_socket_group_member(_socket_gid: Option<u32>, _uid: u32) -> bool {
    false
}

/// Test resolver with a fixed console user id.
#[derive(Debug, Clone)]
pub struct FixedConsoleUserResolver {
    /// Console user id that [`ConsoleUserResolver::console_user_id`] returns.
    pub console_user_id: Option<String>,
    /// Console session id that [`ConsoleUserResolver::console_session_id`] returns.
    pub console_session_id: Option<u32>,
    /// Uids treated as socket-group members (Linux compile-gate tests).
    pub socket_group_uids: Vec<u32>,
}

impl ConsoleUserResolver for FixedConsoleUserResolver {
    fn console_user_id(&self) -> Option<String> {
        self.console_user_id.clone()
    }

    fn console_session_id(&self) -> Option<u32> {
        self.console_session_id
    }

    fn is_socket_group_member(&self, uid: u32) -> bool {
        self.socket_group_uids.contains(&uid)
    }
}

/// Runs [`PeerIdentity::reevaluate`] on the blocking pool (NSS / Win32 lookups must not
/// stall a tokio worker). A panicked or cancelled lookup fails closed: console revoked.
pub(crate) async fn reevaluate_blocking(
    peer: PeerIdentity,
    resolver: Arc<dyn ConsoleUserResolver>,
) -> PeerIdentity {
    let mut fallback = peer.clone();
    match tokio::task::spawn_blocking(move || {
        let mut peer = peer;
        peer.reevaluate(resolver.as_ref());
        peer
    })
    .await
    {
        Ok(peer) => peer,
        Err(_) => {
            fallback.revoke_console();
            fallback
        }
    }
}

/// Resolves [`PeerIdentity`] for an accepted platform stream.
#[cfg(unix)]
pub async fn identify_peer(
    stream: &PlatformStream,
    resolver: &Arc<dyn ConsoleUserResolver>,
) -> PeerIdentity {
    identify_peer_unix(stream, resolver).await
}

/// Resolves [`PeerIdentity`] for an accepted platform stream.
#[cfg(windows)]
pub async fn identify_peer(
    stream: &PlatformStream,
    resolver: &Arc<dyn ConsoleUserResolver>,
) -> PeerIdentity {
    identify_peer_windows(stream, resolver).await
}

#[cfg(unix)]
async fn identify_peer_unix(
    stream: &PlatformStream,
    resolver: &Arc<dyn ConsoleUserResolver>,
) -> PeerIdentity {
    let uid = match stream.peer_uid() {
        Ok(uid) => uid,
        Err(_) => return PeerIdentity::unknown(),
    };
    let uid_or_sid = uid.to_string();
    let peer = PeerIdentity {
        is_console_user: false,
        is_admin: uid == 0,
        uid_or_sid,
        session_id: None,
    };
    reevaluate_blocking(peer, Arc::clone(resolver)).await
}

#[cfg(windows)]
async fn identify_peer_windows(
    stream: &PlatformStream,
    resolver: &Arc<dyn ConsoleUserResolver>,
) -> PeerIdentity {
    let handle = match stream.as_raw_handle() {
        Some(handle) => handle,
        None => return PeerIdentity::unknown(),
    };
    let raw_handle = handle as usize;
    let resolved =
        match tokio::task::spawn_blocking(move || windows_peer::resolve(raw_handle)).await {
            Ok(Ok(identity)) => identity,
            Ok(Err(_)) | Err(_) => PeerIdentity::unknown(),
        };
    reevaluate_blocking(resolved, Arc::clone(resolver)).await
}

#[cfg(unix)]
fn unix_socket_gid(path: &str) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).ok().map(|meta| meta.gid())
}

#[cfg(target_os = "macos")]
fn macos_console_uid() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/dev/console")
        .ok()
        .map(|meta| meta.uid())
}

#[cfg(target_os = "linux")]
fn fracture_group_gid() -> Option<u32> {
    let name = std::ffi::CString::new("fracture").ok()?;
    let mut buf = vec![0u8; 1024];
    loop {
        // SAFETY: `group` is plain-old-data fully written by getgrnam_r on success.
        let mut group: libc::group = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::group = std::ptr::null_mut();
        // SAFETY: all pointers reference live locals; `buf` length is passed alongside.
        let rc = unsafe {
            libc::getgrnam_r(
                name.as_ptr(),
                &mut group,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        return Some(group.gr_gid);
    }
}

#[cfg(target_os = "linux")]
fn uid_in_group(uid: u32, gid: u32) -> bool {
    let mut buf = vec![0u8; 1024];
    let (pw_name, pw_gid) = loop {
        // SAFETY: `passwd` is plain-old-data fully written by getpwuid_r on success.
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: all pointers reference live locals; `buf` length is passed alongside.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                &mut pwd,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || result.is_null() {
            return false;
        }
        // `pw_name` points into `buf`, which outlives the group lookup below.
        break (pwd.pw_name, pwd.pw_gid);
    };
    if pw_gid == gid {
        return true;
    }
    let mut ngroups: libc::c_int = 64;
    let mut groups = vec![0 as libc::gid_t; ngroups as usize];
    // SAFETY: `pw_name` is a NUL-terminated string inside `buf`; `groups` holds `ngroups` slots.
    let rc = unsafe { libc::getgrouplist(pw_name, pw_gid, groups.as_mut_ptr(), &mut ngroups) };
    if rc < 0 {
        groups.resize(ngroups.max(0) as usize, 0);
        // SAFETY: as above, with the size the first call asked for.
        let _ = unsafe { libc::getgrouplist(pw_name, pw_gid, groups.as_mut_ptr(), &mut ngroups) };
    }
    groups
        .into_iter()
        .take(ngroups.max(0) as usize)
        .any(|candidate| candidate == gid)
}

/// Shared by [`accept_connections`](crate::wire::server::accept_connections).
pub(crate) fn system_resolver_for_path(path: &str) -> Arc<dyn ConsoleUserResolver> {
    Arc::new(SystemConsoleUserResolver::from_socket_path(path))
}

#[cfg(windows)]
mod windows_peer {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{
        AllocateAndInitializeSid, CheckTokenMembership, FreeSid, GetTokenInformation, RevertToSelf,
        TokenSessionId, TokenUser, PSID, SECURITY_NT_AUTHORITY, SID_IDENTIFIER_AUTHORITY,
        TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSGetActiveConsoleSessionId, WTSQueryUserToken,
    };
    use windows_sys::Win32::System::SystemServices::{
        DOMAIN_ALIAS_RID_ADMINS, SECURITY_BUILTIN_DOMAIN_RID,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

    use super::PeerIdentity;

    /// Reverts the calling thread's impersonation on drop.
    struct Impersonation;

    impl Impersonation {
        fn begin(pipe: HANDLE) -> Result<Self, ()> {
            // SAFETY: `pipe` is the live server end of an accepted named pipe.
            if unsafe { ImpersonateNamedPipeClient(pipe) } == 0 {
                return Err(());
            }
            Ok(Self)
        }
    }

    impl Drop for Impersonation {
        fn drop(&mut self) {
            // SAFETY: restores the thread's own token; no arguments.
            if unsafe { RevertToSelf() } == 0 {
                // SAFETY (policy): if the revert fails this pooled thread would keep the
                // client's token and run later work with client rights; never continue.
                std::process::abort();
            }
        }
    }

    /// Owned token handle closed on drop.
    struct Token(HANDLE);

    impl Drop for Token {
        fn drop(&mut self) {
            // SAFETY: handle came from a successful Open*/WTSQuery* call and is owned here.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// Resolves SID and admin membership from the pipe client's impersonation token
    /// (not by re-opening the client PID, which can race with PID reuse).
    /// Must run on one thread: impersonation is per-thread.
    pub(super) fn resolve(handle: usize) -> Result<PeerIdentity, ()> {
        let pipe = handle as HANDLE;
        let token = {
            let _guard = Impersonation::begin(pipe)?;
            let mut raw = std::ptr::null_mut();
            // SAFETY: the thread is impersonating; `raw` receives an owned handle.
            // OpenAsSelf = 1 so the open is evaluated against the service, not the client.
            if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut raw) } == 0 {
                return Err(());
            }
            Token(raw)
        };
        let uid_or_sid = sid_string_from_token(token.0)?;
        let session_id = Some(token_session_id(token.0)?);
        // Fail closed: a membership error means not admin.
        let is_admin = check_administrators(token.0).unwrap_or(false);
        Ok(PeerIdentity {
            uid_or_sid,
            is_console_user: false,
            is_admin,
            session_id,
        })
    }

    fn token_session_id(token: HANDLE) -> Result<u32, ()> {
        let mut session = 0u32;
        let mut returned = 0u32;
        // SAFETY: `session` is a live u32 and the size passed matches it.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenSessionId,
                (&mut session as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
                &mut returned,
            )
        };
        if ok == 0 {
            return Err(());
        }
        Ok(session)
    }

    fn sid_string_from_token(token: HANDLE) -> Result<String, ()> {
        let mut needed = 0u32;
        // SAFETY: size query with a null buffer.
        unsafe {
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        }
        if needed == 0 {
            return Err(());
        }
        // u64 backing keeps TOKEN_USER (pointer-aligned) correctly aligned.
        let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
        // SAFETY: buffer holds at least `needed` bytes.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                needed,
                &mut needed,
            )
        };
        if ok == 0 {
            return Err(());
        }
        // SAFETY: on success the buffer starts with a TOKEN_USER whose SID points into it.
        let user = unsafe { &*(buffer.as_ptr() as *const TOKEN_USER) };
        sid_to_string(user.User.Sid)
    }

    fn sid_to_string(sid: PSID) -> Result<String, ()> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: `sid` is valid for the call; `raw` receives a LocalAlloc'd wide string.
        if unsafe { ConvertSidToStringSidW(sid, &mut raw) } == 0 || raw.is_null() {
            return Err(());
        }
        let mut len = 0usize;
        // SAFETY: `raw` is NUL-terminated.
        while unsafe { *raw.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` code units were just verified readable.
        let slice = unsafe { std::slice::from_raw_parts(raw, len) };
        let value = String::from_utf16_lossy(slice);
        // SAFETY: `raw` was allocated by ConvertSidToStringSidW (LocalAlloc).
        unsafe {
            LocalFree(raw.cast());
        }
        Ok(value)
    }

    /// `CheckTokenMembership` needs an impersonation token; `OpenThreadToken` provides one.
    /// An unelevated admin has Administrators as deny-only, so it is (correctly) not admin.
    fn check_administrators(token: HANDLE) -> Result<bool, ()> {
        let authority: SID_IDENTIFIER_AUTHORITY = SECURITY_NT_AUTHORITY;
        let mut admin_sid = std::ptr::null_mut();
        // SAFETY: out-pointer is a live local; sub-authorities are constants.
        let allocated = unsafe {
            AllocateAndInitializeSid(
                &authority,
                2u8,
                SECURITY_BUILTIN_DOMAIN_RID as u32,
                DOMAIN_ALIAS_RID_ADMINS as u32,
                0,
                0,
                0,
                0,
                0,
                0,
                &mut admin_sid,
            )
        };
        if allocated == 0 {
            return Err(());
        }
        let mut is_member: BOOL = 0;
        // SAFETY: `admin_sid` was allocated above; `token` is a live impersonation token.
        let ok = unsafe { CheckTokenMembership(token, admin_sid, &mut is_member) };
        // SAFETY: frees the SID allocated by AllocateAndInitializeSid.
        unsafe {
            FreeSid(admin_sid);
        }
        if ok == 0 {
            return Err(());
        }
        Ok(is_member != 0)
    }

    pub(super) fn console_session_id() -> Option<u32> {
        // SAFETY: no arguments.
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        // 0xFFFFFFFF: no session is attached to the console.
        (session != u32::MAX).then_some(session)
    }

    pub(super) fn console_sid_string() -> Result<String, ()> {
        // SAFETY: no arguments.
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        let mut raw = std::ptr::null_mut();
        // SAFETY: `raw` receives an owned primary token (needs SeTcbPrivilege; service is SYSTEM).
        if unsafe { WTSQueryUserToken(session, &mut raw) } == 0 {
            return Err(());
        }
        let token = Token(raw);
        sid_string_from_token(token.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privileged_test_can_mutate() {
        assert!(PeerIdentity::privileged_test().can_mutate());
        assert!(!PeerIdentity::unprivileged_test().can_mutate());
        assert!(!PeerIdentity::unknown().can_mutate());
    }

    #[test]
    fn reevaluate_follows_console_switch() {
        let mut peer = PeerIdentity {
            uid_or_sid: "501".to_string(),
            is_console_user: true,
            is_admin: false,
            session_id: None,
        };
        let switched = FixedConsoleUserResolver {
            console_user_id: Some("502".to_string()),
            console_session_id: None,
            socket_group_uids: Vec::new(),
        };
        peer.reevaluate(&switched);
        assert!(!peer.can_mutate(), "old session denied after switch");
        let back = FixedConsoleUserResolver {
            console_user_id: Some("501".to_string()),
            console_session_id: None,
            socket_group_uids: Vec::new(),
        };
        peer.reevaluate(&back);
        assert!(peer.can_mutate());
    }

    #[test]
    fn console_decision_requires_sid_and_session() {
        let sid = "S-1-5-21-1";
        assert!(console_identity_matches(sid, Some(1), Some(sid), Some(1)));
        assert!(!console_identity_matches(sid, Some(2), Some(sid), Some(1)));
        assert!(!console_identity_matches(
            sid,
            Some(1),
            Some("S-1-5-21-2"),
            Some(1)
        ));
        assert!(!console_identity_matches(sid, None, Some(sid), Some(1)));
        assert!(!console_identity_matches(sid, Some(1), Some(sid), None));
        assert!(!console_identity_matches(sid, Some(1), None, Some(1)));
        // Unix: no sessions on either side.
        assert!(console_identity_matches("501", None, Some("501"), None));
    }

    #[test]
    fn reevaluate_denies_same_account_other_session() {
        let mut peer = PeerIdentity {
            uid_or_sid: "S-1-5-21-1".to_string(),
            is_console_user: false,
            is_admin: false,
            session_id: Some(3),
        };
        let console = |session| FixedConsoleUserResolver {
            console_user_id: Some("S-1-5-21-1".to_string()),
            console_session_id: Some(session),
            socket_group_uids: Vec::new(),
        };
        peer.reevaluate(&console(1));
        assert!(!peer.can_mutate());
        peer.reevaluate(&console(3));
        assert!(peer.can_mutate());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_group_lookup_root_in_root_group() {
        assert!(uid_in_group(0, 0));
        assert!(!uid_in_group(u32::MAX - 1, 0));
    }

    #[test]
    fn resolver_marks_matching_uid_as_console() {
        let resolver = FixedConsoleUserResolver {
            console_user_id: Some("501".to_string()),
            console_session_id: None,
            socket_group_uids: Vec::new(),
        };
        assert_eq!(resolver.console_user_id().as_deref(), Some("501"));
        assert!(!resolver.is_socket_group_member(501));
    }

    struct PanicResolver;
    impl ConsoleUserResolver for PanicResolver {
        fn console_user_id(&self) -> Option<String> {
            panic!("nss exploded");
        }
    }

    fn peer_501() -> PeerIdentity {
        PeerIdentity {
            uid_or_sid: "501".to_string(),
            is_console_user: false,
            is_admin: false,
            session_id: None,
        }
    }

    fn fixed(id: &str) -> Arc<dyn ConsoleUserResolver> {
        Arc::new(FixedConsoleUserResolver {
            console_user_id: Some(id.to_string()),
            console_session_id: None,
            socket_group_uids: Vec::new(),
        })
    }

    #[tokio::test]
    async fn reevaluate_blocking_matches_console() {
        assert!(reevaluate_blocking(peer_501(), fixed("501"))
            .await
            .can_mutate());
        assert!(!reevaluate_blocking(peer_501(), fixed("502"))
            .await
            .can_mutate());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn reevaluate_blocking_lets_other_task_progress_first() {
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&done);
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let observed = Arc::clone(&done);
        struct Probe(
            Arc<std::sync::atomic::AtomicBool>,
            std::sync::atomic::AtomicBool,
        );
        impl ConsoleUserResolver for Probe {
            fn console_user_id(&self) -> Option<String> {
                std::thread::sleep(std::time::Duration::from_millis(200));
                self.1.store(
                    self.0.load(std::sync::atomic::Ordering::SeqCst),
                    std::sync::atomic::Ordering::SeqCst,
                );
                Some("501".to_string())
            }
        }
        let probe = Arc::new(Probe(observed, std::sync::atomic::AtomicBool::new(false)));
        let peer = reevaluate_blocking(peer_501(), probe.clone()).await;
        assert!(peer.can_mutate());
        assert!(
            probe.1.load(std::sync::atomic::Ordering::SeqCst),
            "other task ran while the lookup was blocked"
        );
    }

    #[tokio::test]
    async fn reevaluate_blocking_panic_fails_closed() {
        let mut peer = peer_501();
        peer.is_console_user = true;
        let out = reevaluate_blocking(peer, Arc::new(PanicResolver)).await;
        assert!(!out.is_console_user);
        assert!(!out.can_mutate());
    }
}
