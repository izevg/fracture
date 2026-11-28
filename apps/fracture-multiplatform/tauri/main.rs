#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    run_native_update_helper();
    fracture_multiplatform_lib::run();
}

#[cfg(target_os = "linux")]
fn run_native_update_helper() {
    if let Some(code) = fracture_multiplatform_lib::maybe_run_package_helper() {
        std::process::exit(code);
    }
}

#[cfg(not(target_os = "linux"))]
fn run_native_update_helper() {}
