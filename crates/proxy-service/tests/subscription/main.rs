//! Subscription integration tests. They spawn `#!/bin/sh` mock-xray fixtures, so the suite is unix-only.
#![cfg(unix)]

#[path = "../support/mod.rs"]
mod support;

mod cache;
