//! Connection carousel on the desktop service. canon.connect-carousel.
//!
//! proxy-core decides (planner, probe config, verdict), `proxy-probe` does the
//! probe I/O, this module orchestrates and persists. The command actor owns the
//! counters and timers; nothing here holds a lock across I/O.

pub mod collapse;
pub mod egress;
pub mod orchestrator;
pub mod report;
pub mod store_io;

pub use collapse::{CarouselState, CollapseDetector, QualitySample, ReprobeBudget, ReprobeDenied};
pub use egress::{egress_passes, EgressGate, EgressOutcome, ProbeEgressGate};
pub use orchestrator::{
    deadline_resolution, pick_profile_outbound, resolve_and_persist, resolve_and_persist_scoped,
    run_carousel, run_carousel_scoped, ActiveOverlay, CarouselDriver, DriverRequest, ProbeLauncher,
    ProbeRunner, ProductionDriver, ReqwestRunner, Resolution, ResolvePath, XrayLauncher,
};
