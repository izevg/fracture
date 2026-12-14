use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use crate::error::{OsProxyError, RouteErrorKind, RouteOperation};
use crate::route::{
    planned_route_entries, unix_time_ms, validate_interface_name, DnsSnapshot, RouteApplyResult,
    RouteEntry, RouteStep, TunnelRouteAdapter, TunnelRoutePlan, TunnelRouteSnapshot,
    TunnelSnapshotState, TUNNEL_SNAPSHOT_VERSION,
};

pub fn load_tunnel_snapshot(path: &Path) -> Result<Option<TunnelRouteSnapshot>, OsProxyError> {
    match fs::read_to_string(path) {
        Ok(contents) => serde_json::from_str(&contents).map(Some).map_err(|error| {
            OsProxyError::route_kind(
                RouteOperation::Parse,
                RouteErrorKind::Parse,
                format!("invalid tunnel snapshot {}: {error}", path.display()),
            )
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(OsProxyError::route_kind(
            RouteOperation::Persist,
            RouteErrorKind::Persist,
            format!("failed to read {}: {error}", path.display()),
        )),
    }
}

pub fn save_tunnel_snapshot(
    path: &Path,
    snapshot: &TunnelRouteSnapshot,
) -> Result<(), OsProxyError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|error| {
                OsProxyError::route_kind(
                    RouteOperation::Persist,
                    RouteErrorKind::Persist,
                    format!("failed to create {}: {error}", parent.display()),
                )
            })?;
        }
    }

    let json = serde_json::to_string_pretty(snapshot).map_err(|error| {
        OsProxyError::route_kind(
            RouteOperation::Persist,
            RouteErrorKind::Persist,
            format!("failed to serialize tunnel snapshot: {error}"),
        )
    })?;

    let tmp = path.with_extension("json.tmp");
    write_snapshot_atomic(path, &tmp, json.as_bytes())
}

fn write_snapshot_atomic(path: &Path, tmp: &Path, bytes: &[u8]) -> Result<(), OsProxyError> {
    let persist_err = |error: std::io::Error| {
        OsProxyError::route_kind(
            RouteOperation::Persist,
            RouteErrorKind::Persist,
            format!("failed to write {}: {error}", path.display()),
        )
    };

    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(tmp)
        .map_err(persist_err)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tmp, fs::Permissions::from_mode(0o600)).map_err(persist_err)?;
    }

    file.write_all(bytes).map_err(persist_err)?;
    file.sync_all().map_err(persist_err)?;
    drop(file);
    fs::rename(tmp, path).map_err(persist_err)
}

fn checkpoint_path(path: &Path) -> std::path::PathBuf {
    path.with_extension("json.pre")
}

fn remove_file_if_exists(path: &Path) -> Result<(), OsProxyError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(OsProxyError::route_kind(
            RouteOperation::Persist,
            RouteErrorKind::Persist,
            format!("failed to remove {}: {error}", path.display()),
        )),
    }
}

fn save_pre_add_checkpoint(path: Option<&Path>) -> Result<(), OsProxyError> {
    let Some(path) = path else {
        return Ok(());
    };
    let checkpoint = checkpoint_path(path);
    fs::copy(path, &checkpoint).map_err(|error| {
        OsProxyError::route_kind(
            RouteOperation::Persist,
            RouteErrorKind::Persist,
            format!("failed to checkpoint {}: {error}", checkpoint.display()),
        )
    })?;
    Ok(())
}

fn reinstate_pre_add_checkpoint(path: Option<&Path>) -> Result<(), OsProxyError> {
    let Some(path) = path else {
        return Ok(());
    };
    let checkpoint = checkpoint_path(path);
    fs::rename(&checkpoint, path).map_err(|error| {
        OsProxyError::route_kind(
            RouteOperation::Persist,
            RouteErrorKind::Persist,
            format!(
                "failed to reinstate pre-add checkpoint {}: {error}",
                checkpoint.display()
            ),
        )
    })
}

fn clear_pre_add_checkpoint(path: Option<&Path>) -> Result<(), OsProxyError> {
    match path {
        Some(path) => remove_file_if_exists(&checkpoint_path(path)),
        None => Ok(()),
    }
}

pub fn clear_tunnel_snapshot(path: &Path) -> Result<(), OsProxyError> {
    remove_file_if_exists(path)?;
    remove_file_if_exists(&checkpoint_path(path))
}

pub fn restore_tunnel_snapshot_file(
    adapter: &dyn TunnelRouteAdapter,
    path: &Path,
) -> Result<(), OsProxyError> {
    match load_tunnel_snapshot(path)? {
        None => Ok(()),
        Some(snapshot) => restore_loaded_snapshot(adapter, &snapshot, path),
    }
}

/// Restores `snapshot`; on a partial failure rewrites the file with ONLY what is still
/// live so the next restore/apply retries just those steps instead of being bricked.
fn restore_loaded_snapshot(
    adapter: &dyn TunnelRouteAdapter,
    snapshot: &TunnelRouteSnapshot,
    path: &Path,
) -> Result<(), OsProxyError> {
    match adapter.restore(snapshot) {
        Ok(()) => clear_tunnel_snapshot(path),
        Err(error) => {
            if let OsProxyError::RouteLeftover {
                leftover,
                dns_pending,
                ..
            } = &error
            {
                let remaining = TunnelRouteSnapshot {
                    added_routes: leftover.clone(),
                    dns: if *dns_pending {
                        snapshot.dns.clone()
                    } else {
                        DnsSnapshot::Empty
                    },
                    ..snapshot.clone()
                };
                let _ = save_tunnel_snapshot(path, &remaining);
            }
            Err(error)
        }
    }
}

pub fn apply_tunnel_routes(
    adapter: &dyn TunnelRouteAdapter,
    plan: &TunnelRoutePlan,
    snapshot_path: &Path,
) -> Result<TunnelRouteSnapshot, OsProxyError> {
    if let Some(existing) = load_tunnel_snapshot(snapshot_path)? {
        // Whatever the old snapshot says (applied, crashed mid-apply, other plan, other
        // physical gateway after a Wi-Fi flap): undo it first, then apply fresh. A
        // "re-apply on top" would add routes/DNS no snapshot records, and would capture
        // our own DNS override as the "original" to restore.
        restore_loaded_snapshot(adapter, &existing, snapshot_path)?;
    }

    apply_plan(adapter, plan, Some(snapshot_path))
}

pub fn apply_plan<A: TunnelRouteAdapter + ?Sized>(
    adapter: &A,
    plan: &TunnelRoutePlan,
    snapshot_path: Option<&Path>,
) -> Result<TunnelRouteSnapshot, OsProxyError> {
    validate_interface_name(&plan.tun_interface)?;
    let physical = adapter.physical_default(Some(plan.tun_interface.as_str()))?;
    adapter.validate_physical_interface(&physical.interface)?;
    let dns = adapter.capture_dns_for_physical(plan, &physical)?;
    let planned = planned_route_entries(plan, &physical);

    let mut snapshot = TunnelRouteSnapshot {
        version: TUNNEL_SNAPSHOT_VERSION,
        physical,
        added_routes: Vec::new(),
        dns,
        created_at_ms: unix_time_ms(),
        state: TunnelSnapshotState::Applying,
        plan: Some(plan.clone()),
    };
    persist_progress(snapshot_path, &snapshot)?;

    for entry in planned {
        if let Err(error) = apply_entry(adapter, entry, &mut snapshot, snapshot_path) {
            return Err(abort_apply(adapter, snapshot_path, snapshot, false, error));
        }
    }

    // The captured (original) DNS stays in the snapshot; it is persisted as `applying`
    // already, so a crash inside apply_dns restores it.
    match adapter.apply_dns(plan, &snapshot.dns) {
        Ok(applied_dns) => snapshot.dns = applied_dns,
        Err(error) => return Err(abort_apply(adapter, snapshot_path, snapshot, true, error)),
    }

    snapshot.state = TunnelSnapshotState::Applied;
    if let Err(error) = persist_progress(snapshot_path, &snapshot) {
        return Err(abort_apply(adapter, snapshot_path, snapshot, true, error));
    }
    Ok(snapshot)
}

/// One transactional step: query → record `pending` (with the real `preexisting`) →
/// persist → mutate → mark `done` → persist.
fn apply_entry<A: TunnelRouteAdapter + ?Sized>(
    adapter: &A,
    mut entry: RouteEntry,
    snapshot: &mut TunnelRouteSnapshot,
    path: Option<&Path>,
) -> Result<(), OsProxyError> {
    if let Some(found) = adapter.query_route(&entry)? {
        if !entry.matches_existing(&found) {
            return Err(route_conflict(&entry, &found.describe()));
        }
        entry.preexisting = true;
        entry.step = RouteStep::Done;
        snapshot.added_routes.push(entry);
        return persist_progress(path, snapshot);
    }

    save_pre_add_checkpoint(path)?;
    entry.preexisting = false;
    entry.step = RouteStep::Pending;
    snapshot.added_routes.push(entry.clone());
    if let Err(error) = persist_progress(path, snapshot) {
        // Nothing mutated yet: drop the step and checkpoint so rollback does not touch the OS.
        snapshot.added_routes.pop();
        let _ = clear_pre_add_checkpoint(path);
        return Err(error);
    }

    let last = snapshot.added_routes.len() - 1;
    match adapter.add_route(&entry)? {
        RouteApplyResult::Added => {
            snapshot.added_routes[last].step = RouteStep::Done;
            // A save failure here leaves the file at `pending`; the caller rolls the mutation back.
            persist_progress(path, snapshot)?;
            clear_pre_add_checkpoint(path)
        }
        RouteApplyResult::Preexisting => {
            confirm_preexisting_entry(adapter, &entry, snapshot, last, path)
        }
    }
}

fn confirm_preexisting_entry<A: TunnelRouteAdapter + ?Sized>(
    adapter: &A,
    entry: &RouteEntry,
    snapshot: &mut TunnelRouteSnapshot,
    last: usize,
    path: Option<&Path>,
) -> Result<(), OsProxyError> {
    // Mark unowned and persist to disk BEFORE the fallible confirmation query so neither
    // rollback nor crash recovery can ever delete a competing owner's route. If persisting
    // fails (e.g. `.json.tmp` obstructed), atomically reinstate the pre-add checkpoint so
    // disk never retains the competitor as Pending + preexisting=false.
    snapshot.added_routes[last].preexisting = true;
    snapshot.added_routes[last].step = RouteStep::Done;
    if let Err(persist_error) = persist_progress(path, snapshot) {
        if let Err(reinstate_error) = reinstate_pre_add_checkpoint(path) {
            return Err(OsProxyError::route_kind(
                RouteOperation::Persist,
                RouteErrorKind::Persist,
                format!("{persist_error}; {reinstate_error}"),
            ));
        }
        return Err(persist_error);
    }
    clear_pre_add_checkpoint(path)?;
    match adapter.query_route(entry)? {
        Some(found) if entry.matches_existing(&found) => Ok(()),
        Some(found) => Err(route_conflict(entry, &found.describe())),
        None if adapter.supports_route_query() => Err(OsProxyError::route(
            RouteOperation::Apply,
            format!(
                "route add {} reported already exists, but route is absent",
                entry.destination
            ),
        )),
        None => Ok(()),
    }
}

fn route_conflict(entry: &RouteEntry, existing: &str) -> OsProxyError {
    OsProxyError::RouteConflict {
        destination: entry.destination.to_string(),
        existing: existing.to_string(),
    }
}

/// Rolls back everything recorded so far. Returns the original error when the unwind was
/// clean, otherwise `RouteLeftover` (and rewrites the snapshot with only the leftovers).
fn abort_apply<A: TunnelRouteAdapter + ?Sized>(
    adapter: &A,
    path: Option<&Path>,
    mut snapshot: TunnelRouteSnapshot,
    dns_touched: bool,
    cause: OsProxyError,
) -> OsProxyError {
    let mut outcome = unwind(adapter, &snapshot, dns_touched);
    if outcome.is_clean() {
        if let Some(path) = path {
            if let Err(clear_error) = clear_tunnel_snapshot(path) {
                return OsProxyError::route_kind(
                    RouteOperation::Persist,
                    RouteErrorKind::Persist,
                    format!("{cause}; snapshot cleanup failed: {clear_error}"),
                );
            }
        }
        return cause;
    }

    snapshot.added_routes = outcome.leftover.clone();
    if !outcome.dns_failed {
        snapshot.dns = DnsSnapshot::Empty;
    }
    if let Err(persist_error) = persist_progress(path, &snapshot) {
        outcome
            .errors
            .push(format!("leftover snapshot save: {persist_error}"));
    }
    let _ = clear_pre_add_checkpoint(path);
    OsProxyError::RouteLeftover {
        cause: format!("{cause}; rollback: {}", outcome.errors.join("; ")),
        leftover: outcome.leftover,
        dns_pending: outcome.dns_failed,
    }
}

pub fn restore_plan<A: TunnelRouteAdapter + ?Sized>(
    adapter: &A,
    snap: &TunnelRouteSnapshot,
) -> Result<(), OsProxyError> {
    if snap.is_empty() {
        return Ok(());
    }

    let outcome = unwind(adapter, snap, true);
    if outcome.is_clean() {
        return Ok(());
    }
    Err(OsProxyError::RouteLeftover {
        cause: format!("restore failed: {}", outcome.errors.join("; ")),
        leftover: outcome.leftover,
        dns_pending: outcome.dns_failed,
    })
}

struct Unwind {
    leftover: Vec<RouteEntry>,
    dns_failed: bool,
    errors: Vec<String>,
}

impl Unwind {
    fn is_clean(&self) -> bool {
        self.leftover.is_empty() && !self.dns_failed
    }
}

fn unwind<A: TunnelRouteAdapter + ?Sized>(
    adapter: &A,
    snap: &TunnelRouteSnapshot,
    restore_dns: bool,
) -> Unwind {
    let mut outcome = Unwind {
        leftover: Vec::new(),
        dns_failed: false,
        errors: Vec::new(),
    };
    for entry in snap.added_routes.iter().rev() {
        if let Err(error) = undo_entry(adapter, entry) {
            outcome.errors.push(error.to_string());
            outcome.leftover.push(entry.clone());
        }
    }
    // Leftovers were collected newest-first; keep snapshot order (oldest-first).
    outcome.leftover.reverse();
    if restore_dns {
        if let Err(error) = adapter.restore_dns(&snap.dns) {
            outcome.errors.push(error.to_string());
            outcome.dns_failed = true;
        }
    }
    outcome
}

/// Deletes one route we own. A `pending` step (crash between persist and mutate, or an
/// unknown add outcome) is only deleted when the live route is exactly what we would add.
fn undo_entry<A: TunnelRouteAdapter + ?Sized>(
    adapter: &A,
    entry: &RouteEntry,
) -> Result<(), OsProxyError> {
    if entry.preexisting {
        return Ok(());
    }
    if entry.step == RouteStep::Pending {
        match adapter.query_route(entry)? {
            Some(found) if entry.matches_existing(&found) => {}
            _ => return Ok(()),
        }
    }
    adapter.delete_route(entry).map(|_| ())
}

fn persist_progress(
    path: Option<&Path>,
    snapshot: &TunnelRouteSnapshot,
) -> Result<(), OsProxyError> {
    match path {
        Some(path) => save_tunnel_snapshot(path, snapshot),
        None => Ok(()),
    }
}
