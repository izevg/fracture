//! Frontend-facing DTOs for Tauri invoke commands and tray status.

use proxy_core::{
    BypassEntry, ServiceState, StatusSnapshot, SubscriptionMetadata, SubscriptionProgress,
    WhitelistEntry,
};

#[allow(unused_imports)]
pub use proxy_core::{
    LogEvent, LogLevel, LogSource, LogTailResponse, MetricsSource, RuntimeMetricsSnapshot,
};
use serde::{Deserialize, Serialize};

/// High-level connection label shown in the tray and settings UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusLabel {
    Connected,
    Disabled,
    Error,
}

/// Hint for automatic or manual recovery after sleep/wake or stale OS proxy state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryHint {
    None,
    Recovering,
    RestartEngine,
    ReapplyProxy,
    DisableProxy,
}

/// Status snapshot enriched with a display label for the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusView {
    pub label: StatusLabel,
    pub snapshot: StatusSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_hint: Option<RecoveryHint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_message: Option<String>,
}

impl StatusView {
    pub fn from_snapshot(snapshot: StatusSnapshot) -> Self {
        let label = derive_status_label(&snapshot);
        Self {
            label,
            snapshot,
            recovery_hint: None,
            recovery_message: None,
        }
    }

    pub fn proxy_enabled(&self) -> bool {
        self.snapshot.proxy.enabled
    }

    pub fn status_text(&self) -> String {
        format!("Status: {}", status_label_display(self.label))
    }

    pub fn toggle_text(&self) -> &'static str {
        if self.proxy_enabled() {
            "Disable Proxy"
        } else {
            "Enable Proxy"
        }
    }
}

fn derive_status_label(snapshot: &StatusSnapshot) -> StatusLabel {
    if snapshot.service.state == ServiceState::Error
        || snapshot.service.last_error.is_some()
        || snapshot.engine.last_error.is_some()
        || snapshot.proxy.last_error.is_some()
    {
        return StatusLabel::Error;
    }

    if snapshot.proxy.enabled && snapshot.engine.listening {
        StatusLabel::Connected
    } else {
        StatusLabel::Disabled
    }
}

fn status_label_display(label: StatusLabel) -> &'static str {
    match label {
        StatusLabel::Connected => "Connected",
        StatusLabel::Disabled => "Disabled",
        StatusLabel::Error => "Error",
    }
}

/// Whitelist and bypass rules returned to the settings UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulesView {
    pub whitelist: Vec<WhitelistEntry>,
    pub bypass: Vec<BypassEntry>,
}

/// Per-list rule diff counts for dry-run apply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleDelta {
    pub added: u32,
    pub modified: u32,
    pub removed: u32,
}

/// Dry-run summary before applying rule changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplySummary {
    pub whitelist: RuleDelta,
    pub bypass: RuleDelta,
    pub needs_xray_restart: bool,
    pub updates_os_bypass: bool,
}

/// Result of a subscription install or update, including streamed progress phases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionResult {
    pub metadata: SubscriptionMetadata,
    pub phases: Vec<SubscriptionProgress>,
}

/// Computes rule diff counts and side-effect flags for a dry-run apply.
pub fn compute_apply_summary(current: &RulesView, proposed: &RulesView) -> ApplySummary {
    let (whitelist_added, whitelist_modified, whitelist_removed) =
        diff_rules(&current.whitelist, &proposed.whitelist);
    let (bypass_added, bypass_modified, bypass_removed) =
        diff_rules(&current.bypass, &proposed.bypass);

    let whitelist_changed = whitelist_added + whitelist_modified + whitelist_removed > 0;
    let bypass_changed = bypass_added + bypass_modified + bypass_removed > 0;

    ApplySummary {
        whitelist: RuleDelta {
            added: whitelist_added,
            modified: whitelist_modified,
            removed: whitelist_removed,
        },
        bypass: RuleDelta {
            added: bypass_added,
            modified: bypass_modified,
            removed: bypass_removed,
        },
        needs_xray_restart: whitelist_changed || bypass_changed,
        updates_os_bypass: bypass_changed,
    }
}

fn diff_rules<T>(current: &[T], proposed: &[T]) -> (u32, u32, u32)
where
    T: RuleEntry,
{
    let current_by_id: std::collections::HashMap<_, _> =
        current.iter().map(|entry| (entry.id(), entry)).collect();
    let proposed_by_id: std::collections::HashMap<_, _> =
        proposed.iter().map(|entry| (entry.id(), entry)).collect();

    let mut added = 0u32;
    let mut modified = 0u32;
    let mut removed = 0u32;

    for (id, proposed_entry) in &proposed_by_id {
        match current_by_id.get(id) {
            None => added += 1,
            Some(current_entry) if !current_entry.same_content(proposed_entry) => modified += 1,
            _ => {}
        }
    }

    for id in current_by_id.keys() {
        if !proposed_by_id.contains_key(id) {
            removed += 1;
        }
    }

    (added, modified, removed)
}

trait RuleEntry {
    fn id(&self) -> uuid::Uuid;
    fn same_content(&self, other: &Self) -> bool;
}

impl RuleEntry for WhitelistEntry {
    fn id(&self) -> uuid::Uuid {
        self.id
    }

    fn same_content(&self, other: &Self) -> bool {
        self.enabled == other.enabled
            && self.comment == other.comment
            && self.value == other.value
            && self.kind == other.kind
    }
}

impl RuleEntry for BypassEntry {
    fn id(&self) -> uuid::Uuid {
        self.id
    }

    fn same_content(&self, other: &Self) -> bool {
        self.enabled == other.enabled
            && self.comment == other.comment
            && self.value == other.value
            && self.kind == other.kind
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::RuleKind;

    #[test]
    fn apply_summary_detects_whitelist_and_bypass_changes() {
        let current = RulesView {
            whitelist: vec![WhitelistEntry::new("example.com", RuleKind::Domain)],
            bypass: vec![],
        };
        let mut proposed = current.clone();
        proposed
            .bypass
            .push(BypassEntry::new("10.0.0.0/8", RuleKind::Cidr));

        let summary = compute_apply_summary(&current, &proposed);
        assert_eq!(summary.whitelist.added, 0);
        assert_eq!(summary.bypass.added, 1);
        assert!(summary.needs_xray_restart);
        assert!(summary.updates_os_bypass);
    }
}
