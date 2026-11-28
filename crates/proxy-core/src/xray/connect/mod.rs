//! Connection carousel contracts: overlay knobs, persisted store, probe types.
//!
//! Types only (canon.connect-carousel C1): planner, probe-config builder and the
//! I/O runner live elsewhere.

pub mod overlay;
pub mod plan;
pub mod probe;
pub mod store;

pub use overlay::{ConnectOverlay, OverlayTarget, ProfileIdentity, UtlsFingerprint};
pub use plan::{
    apply_overlay, build_probe_config, candidate_passes, effective_overlay, plan_candidates,
    plan_candidates_scoped, profile_identity, session_egress_proven, verdict, PlanScope,
    ProbeConfigError,
};
pub use probe::{
    Candidate, CandidateOrigin, CandidateResult, ConnectMethodSource, ConnectMethodStatus,
    ProbeErrorKind, ProbeTarget, ProbeTargetKind, ProbeVerdict, TargetResult, PROBE_TARGETS,
};
pub use store::{
    OverlayEntry, OverlayStore, OverlayStoreError, OVERLAY_STORE_MAX_ENTRIES, OVERLAY_STORE_VERSION,
};
