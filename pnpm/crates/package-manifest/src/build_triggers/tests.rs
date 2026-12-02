use super::read_project_manifest_from_cas_paths;
use std::{
    collections::HashMap,
    fs,
};

#[test]
fn reads_project_manifests_from_cas_paths() {
    for (filename, contents, expected_name) in [
        ("package.json5", "{ name: 'json5-package' }", "json5-package"),
        ("package.yaml", "name: yaml-package\n", "yaml-package"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let manifest_path = directory.path().join(filename);
        fs::write(&manifest_path, contents).unwrap();
        let cas_paths = HashMap::from([(filename.to_string(), manifest_path)]);

        assert_eq!(
            read_project_manifest_from_cas_paths(&cas_paths)
                .unwrap()
                .get("name")
                .and_then(serde_json::Value::as_str),
            Some(expected_name),
        );
    }
}
