//! Connection integration tests. They spawn `#!/bin/sh` mock-xray fixtures, so the suite is unix-only.
#![cfg(unix)]

#[path = "../support/mod.rs"]
mod support;

mod restore;
mod supervisor;
mod tunnel_strategy;
