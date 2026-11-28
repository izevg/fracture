//! Windows per-user tray autostart (HKCU Run) — registered on first launch, not from machine MSI.

#[cfg(target_os = "windows")]
pub fn ensure_tray_autostart(exe_path: &std::path::Path) -> Result<(), String> {
    use std::process::Command;

    if tray_autostart_matches(exe_path)? {
        return Ok(());
    }

    let value = format!("\"{}\"", exe_path.display());
    let status = Command::new("reg")
        .args([
            "add",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "Fracture",
            "/t",
            "REG_SZ",
            "/d",
            &value,
            "/f",
        ])
        .status()
        .map_err(|error| format!("failed to run reg.exe: {error}"))?;

    if status.success() {
        Ok(())
    } else {
        Err("failed to register Fracture tray autostart for current user".to_string())
    }
}

#[cfg(target_os = "windows")]
fn tray_autostart_matches(exe_path: &std::path::Path) -> Result<bool, String> {
    use std::process::Command;

    let output = Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "Fracture",
        ])
        .output()
        .map_err(|error| format!("failed to query tray autostart: {error}"))?;

    if !output.status.success() {
        return Ok(false);
    }

    let text = String::from_utf8_lossy(&output.stdout);
    let expected = exe_path.display().to_string();
    Ok(text.contains(&expected))
}

#[cfg(not(target_os = "windows"))]
pub fn ensure_tray_autostart(_exe_path: &std::path::Path) -> Result<(), String> {
    Ok(())
}
