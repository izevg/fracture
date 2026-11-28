use std::path::PathBuf;
use std::time::Duration;

use proxy_service::runtime::engine::XrayEngine;
use proxy_service::runtime::supervisor::{SupervisorConfig, XraySupervisor};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support/fixtures")
        .join(name)
}

#[tokio::test]
async fn supervisor_restarts_then_gives_up() {
    let bin = fixture("exiting-xray.sh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let config_path = dir.path().join("config.json");
    std::fs::write(&config_path, r#"{"log":{}}"#).expect("write");
    // No process env: the engine gets the fixture binary explicitly.
    let mut engine = XrayEngine::new(bin, config_path);
    let mut supervisor = XraySupervisor::new(SupervisorConfig::test_fast());
    supervisor.desired_connected = true;

    let mut starts = 0u8;
    loop {
        starts += 1;
        engine.start().await.expect("start");
        let mut exit = engine.subscribe_exit();
        tokio::time::timeout(Duration::from_secs(3), exit.wait_for(Option::is_some))
            .await
            .expect("fixture exit deadline")
            .expect("fixture exit status");
        assert!(!engine.is_running(), "fixture must exit");
        match supervisor.plan_restart(engine.last_exit_code()) {
            Some(delay) => tokio::time::sleep(delay).await,
            None => break,
        }
        if starts > 8 {
            panic!("did not give up");
        }
    }

    assert!(supervisor.gave_up);
    assert_eq!(starts, 6);
}
