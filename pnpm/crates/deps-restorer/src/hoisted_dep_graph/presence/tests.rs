use super::installed_package_manifest;
use std::fs;

#[test]
fn reads_alternate_manifest_formats() {
    for basename in ["package.json5", "package.yaml"] {
        let root = tempfile::tempdir().unwrap();
        let modules = root.path().join("node_modules");
        let dir = modules.join("tool");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(basename), r#"{"name":"tool","version":"1.0.0"}"#).unwrap();

        let manifest = installed_package_manifest(
            &modules,
            &dir,
            pnpm_package_manifest::PROJECT_MANIFEST_BASENAMES,
        )
        .unwrap();
        assert_eq!(
            manifest.get("name").and_then(|value| value.as_str()),
            Some("tool"),
            "{basename}",
        );
        assert!(
            installed_package_manifest(&modules, &dir, &["package.json"]).is_none(),
            "{basename} is not read when only package.json counts",
        );
    }
}
