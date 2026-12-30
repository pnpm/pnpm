use super::read_manifest;
use std::fs;

#[test]
fn reads_alternate_manifest_formats() {
    for basename in ["package.json5", "package.yaml"] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(basename), r#"{"name":"tool"}"#).unwrap();
        let manifest = read_manifest(dir.path()).unwrap();
        assert_eq!(
            manifest.get("name").and_then(|value| value.as_str()),
            Some("tool"),
            "{basename}",
        );
    }
}

#[test]
fn a_package_without_a_manifest_reads_as_an_empty_object() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(read_manifest(dir.path()).unwrap(), serde_json::json!({}));
}

#[test]
fn a_manifest_that_is_not_a_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("package.json")).unwrap();
    assert!(
        read_manifest(dir.path()).is_err(),
        "a directory at the manifest path must not read as an empty manifest",
    );
}

#[test]
fn the_manifest_is_captured_as_written() {
    let dir = tempfile::tempdir().unwrap();
    let manifest = serde_json::json!({
        "name": "tool",
        "engines": { "runtime": { "name": "node", "version": "24.6.0", "onFail": "download" } },
    });
    fs::write(dir.path().join("package.json"), manifest.to_string()).unwrap();
    assert_eq!(read_manifest(dir.path()).unwrap(), manifest);
}
