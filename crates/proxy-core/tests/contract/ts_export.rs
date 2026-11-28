//! Regenerates committed TS bindings and asserts the output is stable.

#![cfg(feature = "ts")]

use std::fs;
use std::path::{Path, PathBuf};

fn generated_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/fracture-multiplatform/src/types/generated")
}

fn snapshot_dir(dir: &Path) -> std::collections::BTreeMap<String, String> {
    let mut files = std::collections::BTreeMap::new();
    if !dir.is_dir() {
        return files;
    }
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("read generated dir")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("ts"))
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let contents = fs::read_to_string(&path).expect("read generated file");
        files.insert(name, contents);
    }
    files
}

#[test]
fn ts_export() {
    let dir = generated_dir();
    proxy_core::export::export_all_to(&dir).expect("first export");
    let first = snapshot_dir(&dir);
    assert!(
        !first.is_empty(),
        "ts-rs must emit at least one generated .ts file"
    );

    proxy_core::export::export_all_to(&dir).expect("second export");
    let second = snapshot_dir(&dir);
    assert_eq!(
        first, second,
        "second ts-rs export must be bit-identical (stable output)"
    );
}

fn consts_json_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/fracture-multiplatform/gen/android/app/src/test/resources/consts.json")
}

#[test]
fn consts_json_export_is_stable_and_matches_ts() {
    let path = consts_json_path();
    proxy_core::export::export_consts_json_to(&path).expect("first export");
    let first = fs::read_to_string(&path).expect("read consts.json");
    proxy_core::export::export_consts_json_to(&path).expect("second export");
    assert_eq!(
        first,
        fs::read_to_string(&path).expect("reread consts.json")
    );

    let json: serde_json::Value = serde_json::from_str(&first).expect("valid json");
    let ts = proxy_core::export::render_consts_ts().expect("render ts");
    for (name, _) in proxy_core::consts::TABLE {
        assert!(json.get(*name).is_some(), "{name} missing from consts.json");
        assert!(
            ts.contains(&format!("export const {name} = ")),
            "{name} missing from TS"
        );
    }
}
