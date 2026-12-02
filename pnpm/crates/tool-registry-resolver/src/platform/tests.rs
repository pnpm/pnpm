use super::{
    Libc,
    Target,
    targets,
};
use crate::entry::Entry;
use pretty_assertions::assert_eq;

fn entry(fields: serde_json::Value) -> Entry {
    let serde_json::Value::Object(fields) = fields else {
        panic!("an entry is a map");
    };
    Entry::from_fields(fields)
}

const fn target(goos: &'static str, goarch: &'static str) -> Target {
    Target { goos, goarch, libc: None }
}

#[test]
fn the_lockfile_names_differ_from_the_registry_names() {
    let windows = target("windows", "amd64");
    assert_eq!((windows.os(), windows.cpu()), ("win32", "x64"));
    let linux = target("linux", "arm64");
    assert_eq!((linux.os(), linux.cpu()), ("linux", "arm64"));
}

#[test]
fn an_entry_without_supported_envs_supports_every_target() {
    assert!(target("windows", "arm64").is_supported_by(&entry(serde_json::json!({}))));
}

#[test]
fn an_environment_names_a_system_an_architecture_or_both() {
    let tool = entry(serde_json::json!({"supported_envs": ["darwin", "linux/amd64"]}));
    assert!(target("darwin", "arm64").is_supported_by(&tool));
    assert!(target("linux", "amd64").is_supported_by(&tool));
    assert!(!target("linux", "arm64").is_supported_by(&tool));
    assert!(!target("windows", "amd64").is_supported_by(&tool));
    let all = entry(serde_json::json!({"supported_envs": ["all"]}));
    assert!(target("windows", "arm64").is_supported_by(&all));
}

#[test]
fn an_emulated_target_takes_the_amd64_asset() {
    let tool = entry(serde_json::json!({
        "supported_envs": ["linux", "darwin/amd64", "windows/amd64"],
        "rosetta2": true,
    }));
    let mac = target("darwin", "arm64");
    assert!(mac.is_supported_by(&tool));
    assert_eq!(mac.asset_goarch(&tool), "amd64");
    let windows = target("windows", "arm64");
    assert!(!windows.is_supported_by(&tool));
    assert_eq!(windows.asset_goarch(&tool), "arm64");
    assert_eq!(target("linux", "arm64").asset_goarch(&tool), "arm64");
}

#[test]
fn linux_is_listed_once_per_c_library_when_the_entry_tells_them_apart() {
    let plain = targets(&entry(serde_json::json!({})));
    assert_eq!(plain.len(), 6);
    assert!(plain.iter().all(|target| target.libc.is_none()));
    let with_libc = targets(&entry(serde_json::json!({
        "overrides": [{"goos": "linux", "variants": [{"key": "libc", "value": "musl"}]}],
    })));
    let linux: Vec<_> = with_libc
        .iter()
        .filter(|target| target.goos == "linux")
        .collect();
    assert_eq!(linux.len(), 4);
    assert_eq!(linux[0].libc, Some(Libc::Glibc));
    assert_eq!(linux[1].libc, Some(Libc::Musl));
    assert_eq!(with_libc.len(), 8);
}

#[test]
fn an_override_names_a_target_by_any_of_its_conditions() {
    let named = |target: Target, item: serde_json::Value| {
        target.is_named_by(item.as_object().expect("an override is a map"))
    };
    let linux = target("linux", "arm64");
    assert!(named(linux, serde_json::json!({})));
    assert!(named(linux, serde_json::json!({"goos": "linux"})));
    assert!(!named(linux, serde_json::json!({"goos": "linux", "goarch": "amd64"})));
    assert!(named(linux, serde_json::json!({"envs": ["darwin", "linux/arm64"]})));
    assert!(!named(linux, serde_json::json!({"envs": ["darwin", "amd64"]})));
    assert!(!named(linux, serde_json::json!({"variants": [{"key": "libc", "value": "musl"}]})));
    let musl = Target { libc: Some(Libc::Musl), ..linux };
    assert!(named(musl, serde_json::json!({"variants": [{"key": "libc", "value": "musl"}]})));
    assert!(!named(musl, serde_json::json!({"variants": [{"key": "abi", "value": "musl"}]})));
}

#[test]
fn an_override_for_a_c_library_applies_to_that_library_only() {
    let tool = entry(serde_json::json!({
        "asset": "tool",
        "overrides": [{
            "goos": "linux",
            "asset": "tool-musl",
            "variants": [{"key": "libc", "value": "musl"}],
        }],
    }));
    let asset = |libc| {
        let target = Target { goos: "linux", goarch: "amd64", libc };
        target
            .fields_of(&tool)
            .text("asset")
            .map(str::to_string)
    };
    assert_eq!(asset(Some(Libc::Musl)), Some("tool-musl".to_string()));
    assert_eq!(asset(Some(Libc::Glibc)), Some("tool".to_string()));
    assert_eq!(asset(None), Some("tool".to_string()));
}
