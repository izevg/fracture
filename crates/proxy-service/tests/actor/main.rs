//! Actor integration tests. They spawn the `#!/bin/sh` mock-xray fixture, so the suite is unix-only.
#![cfg(unix)]

#[path = "../support/mod.rs"]
mod support;

mod exit;
mod serialization;
