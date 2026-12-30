use super::read_package_json;
use std::fs;

#[test]
fn reads_alternate_manifest_formats() {
    for basename in ["package.json5", "package.yaml"] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(basename), r#"{"name":"tool"}"#).unwrap();
        let manifest = read_package_json(dir.path()).unwrap();
        assert_eq!(
            manifest.get("name").and_then(|value| value.as_str()),
            Some("tool"),
            "{basename}",
        );
    }
}
