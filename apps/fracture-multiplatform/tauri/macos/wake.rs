//! macOS sleep/wake observer (Infrastructure).
//!
//! Listens for `NSWorkspaceDidWakeNotification` and emits a Tauri event so the
//! frontend can recover WKWebView / IPC streams after system sleep.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};

use block2::RcBlock;
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidWakeNotification};
use objc2_foundation::NSNotification;
use tauri::{AppHandle, Emitter};

const SYSTEM_DID_WAKE_EVENT: &str = "system-did-wake";

static REGISTERED: AtomicBool = AtomicBool::new(false);

/// Registers a process-wide observer that emits `system-did-wake` on macOS wake.
pub fn observe_wake(app: AppHandle) {
    if REGISTERED.swap(true, Ordering::SeqCst) {
        return;
    }

    let app_for_block = app.clone();
    let block = RcBlock::new(move |_notification: NonNull<NSNotification>| {
        eprintln!("[macos_wake] NSWorkspaceDidWake → emit {SYSTEM_DID_WAKE_EVENT}");
        if let Err(error) = app_for_block.emit(SYSTEM_DID_WAKE_EVENT, ()) {
            eprintln!("[macos_wake] emit failed: {error}");
        }
    });

    // SAFETY: NSWorkspace notification center APIs; observer retained for process life.
    let observer = unsafe {
        let workspace = NSWorkspace::sharedWorkspace();
        let center = workspace.notificationCenter();
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceDidWakeNotification),
            None,
            None,
            &block,
        )
    };

    // Notification center keeps the observer; forget so Drop does not unregister.
    std::mem::forget(observer);
    std::mem::forget(block);
}

/// Smoke: event name contract for frontend `listen("system-did-wake")`.
/// Runs only on macOS hosts — the module is gated by `cfg(desktop)` on `mod macos` in
/// `lib.rs` and `cfg(target_os = "macos")` on `pub mod wake` in `macos/mod.rs`.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_did_wake_event_name_is_stable() {
        let ipc = include_str!("../../src/shared/ipc/tauri.ts");

        let listener = format!("return listen(\"{SYSTEM_DID_WAKE_EVENT}\",");

        assert_eq!(SYSTEM_DID_WAKE_EVENT, "system-did-wake");
        assert!(ipc
            .lines()
            .any(|line| line.trim_start().starts_with(&listener)));
    }
}
