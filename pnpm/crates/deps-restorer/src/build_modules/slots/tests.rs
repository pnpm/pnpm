use super::package_is_placed;
use std::fs;

#[test]
fn only_package_json_proves_a_placement() {
    for basename in ["package.json5", "package.yaml"] {
        let dir = tempfile::tempdir().unwrap();
        assert!(!package_is_placed(dir.path()).unwrap(), "{basename}");
        fs::write(dir.path().join(basename), r#"{"name":"tool"}"#).unwrap();
        assert!(
            !package_is_placed(dir.path()).unwrap(),
            "{basename} alone cannot tell a finished import from one interrupted before package.json",
        );
        fs::write(dir.path().join("package.json"), r#"{"name":"tool"}"#).unwrap();
        assert!(package_is_placed(dir.path()).unwrap(), "{basename}");
    }
}
