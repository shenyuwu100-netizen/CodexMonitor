use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde_json::Value;

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read_json(relative: &str) -> Value {
    let path = manifest_dir().join(relative);
    let contents = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("Failed to read {path:?}: {error}"));
    serde_json::from_str(&contents)
        .unwrap_or_else(|error| panic!("Failed to parse {path:?}: {error}"))
}

#[test]
fn release_is_a_small_windows_only_nsis_monitor() {
    let config = read_json("tauri.conf.json");
    let window = &config["app"]["windows"][0];
    assert_eq!(window["alwaysOnTop"], true);
    assert_eq!(window["decorations"], false);
    assert!(window["maxWidth"]
        .as_u64()
        .is_some_and(|width| width <= 470));
    assert_eq!(config["bundle"]["targets"], serde_json::json!(["nsis"]));
    assert_eq!(config["bundle"]["createUpdaterArtifacts"], false);
    assert_eq!(
        config["bundle"]["resources"],
        serde_json::json!({
            "../LICENSE": "LICENSE",
            "../THIRD_PARTY_NOTICES.md": "THIRD_PARTY_NOTICES.md"
        })
    );
    assert!(config.get("plugins").is_none());
}

#[test]
fn frontend_capability_is_least_privilege_and_windows_only() {
    let config = read_json("capabilities/default.json");
    let capability = &config["capabilities"][0];
    assert_eq!(capability["platforms"], serde_json::json!(["windows"]));
    let actual = capability["permissions"]
        .as_array()
        .expect("permissions array")
        .iter()
        .map(|value| value.as_str().expect("permission string"))
        .collect::<BTreeSet<_>>();
    let expected = BTreeSet::from([
        "core:event:allow-listen",
        "core:event:allow-unlisten",
        "core:window:allow-start-dragging",
    ]);
    assert_eq!(actual, expected);
}

#[test]
fn tauri_invoke_surface_contains_only_monitor_commands() {
    let source = fs::read_to_string(manifest_dir().join("src/lib.rs")).expect("read lib.rs");
    let handler = source
        .split("tauri::generate_handler![")
        .nth(1)
        .and_then(|tail| tail.split(']').next())
        .expect("invoke handler block");
    for command in [
        "monitor_get_snapshot",
        "monitor_refresh",
        "monitor_set_always_on_top",
        "monitor_hide_to_tray",
        "monitor_minimize",
        "monitor_quit",
    ] {
        assert!(handler.contains(command), "missing {command}");
    }
    for forbidden in ["thread_start", "turn_start", "send_message", "terminal"] {
        assert!(
            !handler.contains(forbidden),
            "forbidden command: {forbidden}"
        );
    }
}

#[test]
fn window_state_persists_only_position_and_size() {
    let source = fs::read_to_string(manifest_dir().join("src/lib.rs")).expect("read lib.rs");
    assert!(source.contains("StateFlags::POSITION"));
    assert!(source.contains("StateFlags::SIZE"));
    assert!(!source.contains("StateFlags::VISIBLE"));
    assert!(!source.contains("StateFlags::FULLSCREEN"));
}
