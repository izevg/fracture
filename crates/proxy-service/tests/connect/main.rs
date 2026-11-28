//! Connection carousel: orchestrator policy (mock launcher + fake runner) and the
//! actor wiring (fake driver). Unix-only: the actor tests spawn `#!/bin/sh` mock xray.
#![cfg(unix)]

#[path = "../support/mod.rs"]
mod support;

mod abort;
mod actor;
mod orchestrator;
