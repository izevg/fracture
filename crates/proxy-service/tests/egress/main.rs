//! Enable: fresh config on every connect and the egress gate before the OS proxy
//! (canon.tunnel-proxy-dead D4/D5). Unix-only: spawns a `#!/bin/sh` mock xray.
#![cfg(unix)]

#[path = "../support/mod.rs"]
mod support;

mod gate;
