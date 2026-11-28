//! Orphaned xray engines (a previous service process died without stopping its
//! child). An orphan keeps the mixed port open, so the new engine cannot bind and
//! the liveness probe would be fooled by a listener that is not ours.

use std::path::Path;

/// Pids of processes running exactly `xray_bin` that were re-parented to init.
/// Input is `ps -axo pid=,ppid=,command=` output. Our own live child has the
/// service as parent, so it never matches.
pub fn parse_orphan_pids(ps_output: &str, xray_bin: &str) -> Vec<u32> {
    ps_output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let pid: u32 = parts.next()?.parse().ok()?;
            let ppid: u32 = parts.next()?.parse().ok()?;
            let command_start = line.find(parts.next()?)?;
            let command = &line[command_start..];
            let runs_our_binary = command == xray_bin
                || command
                    .strip_prefix(xray_bin)
                    .is_some_and(|rest| rest.starts_with(' '));
            (ppid == 1 && runs_our_binary).then_some(pid)
        })
        .collect()
}

#[cfg(unix)]
fn signal(pid: u32, name: &str) {
    let _ = std::process::Command::new("kill")
        .arg(format!("-{name}"))
        .arg(pid.to_string())
        .status();
}

/// Terminates orphaned engines of `xray_bin`; returns how many were found.
/// Blocking: call from `spawn_blocking`.
#[cfg(unix)]
pub fn kill_orphans(xray_bin: &Path) -> usize {
    let Some(bin) = xray_bin.to_str() else {
        return 0;
    };
    let Ok(output) = std::process::Command::new("ps")
        .args(["-axo", "pid=,ppid=,command="])
        .output()
    else {
        return 0;
    };
    let pids = parse_orphan_pids(&String::from_utf8_lossy(&output.stdout), bin);
    for pid in &pids {
        tracing::warn!(pid, "terminating orphaned xray engine");
        signal(*pid, "TERM");
    }
    if !pids.is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(400));
        for pid in &pids {
            signal(*pid, "KILL");
        }
    }
    pids.len()
}

#[cfg(not(unix))]
pub fn kill_orphans(_xray_bin: &Path) -> usize {
    0
}

/// Async wrapper over [`kill_orphans`].
pub async fn reap_orphans(xray_bin: std::path::PathBuf) {
    if let Err(error) = tokio::task::spawn_blocking(move || kill_orphans(&xray_bin)).await {
        tracing::warn!(error = %error, "orphan reaper worker failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIN: &str = "/usr/local/bin/fracture-xray";

    #[test]
    fn matches_only_reparented_engines_of_our_binary() {
        let ps = format!(
            "  100     1 {BIN} run -c /etc/x.json\n\
               101   500 {BIN} run -c /etc/x.json\n\
               102     1 {BIN}-other run\n\
               103     1 /opt/other/xray run\n\
               104     1 {BIN}\n\
             garbage line\n"
        );
        assert_eq!(parse_orphan_pids(&ps, BIN), vec![100, 104]);
    }
}
