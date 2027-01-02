use crate::PackageManifest;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::path::PathBuf;

fn manifest(value: serde_json::Value) -> PackageManifest {
    PackageManifest::from_value(PathBuf::from("package.json"), value)
}

#[test]
fn marks_a_dependency_as_a_tool_and_keeps_its_other_flags() {
    let mut manifest = manifest(json!({
        "dependenciesMeta": { "fake-tool": { "optional": true }, "other": { "injected": true } },
    }));

    manifest.mark_tool("fake-tool").unwrap();
    manifest.mark_tool("new-tool").unwrap();

    assert_eq!(
        manifest.value()["dependenciesMeta"],
        json!({
            "fake-tool": { "optional": true, "tool": true },
            "other": { "injected": true },
            "new-tool": { "tool": true },
        }),
    );
}

#[test]
fn refuses_a_dependencies_meta_that_is_not_an_object() {
    let mut manifest = manifest(json!({ "dependenciesMeta": [] }));

    assert!(manifest.mark_tool("fake-tool").is_err());
}

#[test]
fn unmarking_a_tool_keeps_its_other_flags() {
    let mut manifest = manifest(json!({
        "dependenciesMeta": {
            "optional-tool": { "optional": true, "tool": true },
            "tool": { "tool": true },
            "other": { "injected": true },
        },
    }));

    manifest.unmark_tool("optional-tool");
    manifest.unmark_tool("tool");
    manifest.unmark_tool("other");
    manifest.unmark_tool("absent");

    assert_eq!(
        manifest.value()["dependenciesMeta"],
        json!({ "optional-tool": { "optional": true }, "other": { "injected": true } }),
    );
}

#[test]
fn unmarking_the_last_tool_removes_dependencies_meta() {
    let mut manifest = manifest(json!({ "dependenciesMeta": { "tool": { "tool": true } } }));

    manifest.unmark_tool("tool");

    assert_eq!(*manifest.value(), json!({}));
}

#[test]
fn unmarking_a_tool_keeps_the_order_of_the_other_keys() {
    let mut manifest = manifest(json!({
        "dependenciesMeta": {
            "flagged": { "tool": true, "optional": true, "injected": true },
            "tool": { "tool": true },
            "b": { "injected": true },
            "a": { "injected": true },
        },
    }));

    manifest.unmark_tool("flagged");
    manifest.unmark_tool("tool");

    assert_eq!(
        manifest.value()["dependenciesMeta"].to_string(),
        r#"{"flagged":{"optional":true,"injected":true},"b":{"injected":true},"a":{"injected":true}}"#,
    );
}

#[test]
fn removing_dependencies_meta_keeps_the_order_of_the_other_fields() {
    let mut manifest = manifest(json!({
        "dependenciesMeta": { "tool": { "tool": true } },
        "license": "MIT",
        "type": "module",
    }));

    manifest.unmark_tool("tool");

    assert_eq!(manifest.value().to_string(), r#"{"license":"MIT","type":"module"}"#);
}

#[test]
fn marks_tool_reads_the_flag() {
    let manifest = manifest(json!({
        "dependenciesMeta": { "tool": { "tool": true }, "other": { "optional": true } },
    }));

    assert!(manifest.marks_tool("tool"));
    assert!(!manifest.marks_tool("other"));
    assert!(!manifest.marks_tool("absent"));
}

#[test]
fn remove_injected_markers_keeps_the_other_flags() {
    let mut manifest = json!({
        "name": "app",
        "dependenciesMeta": {
            "marked": { "injected": true },
            "both": { "injected": true, "optional": true },
            "off": { "injected": false },
            "empty": {},
        },
    });
    assert!(crate::has_injected_markers(&manifest));
    crate::remove_injected_markers(&mut manifest);
    assert!(!crate::has_injected_markers(&manifest));
    assert_eq!(
        manifest,
        json!({
            "name": "app",
            "dependenciesMeta": {
                "both": { "optional": true },
                "off": { "injected": false },
                "empty": {},
            },
        }),
    );

    let mut only_markers = json!({ "dependenciesMeta": { "marked": { "injected": true } } });
    crate::remove_injected_markers(&mut only_markers);
    assert_eq!(only_markers, json!({}));
}
