use super::package_is_placed;
use std::fs;

#[test]
fn a_slot_is_placed_with_an_alternate_manifest() {
    for basename in ["package.json5", "package.yaml"] {
        let dir = tempfile::tempdir().unwrap();
        assert!(!package_is_placed(dir.path()).unwrap(), "{basename}");
        fs::write(dir.path().join(basename), r#"{"name":"tool"}"#).unwrap();
        assert!(package_is_placed(dir.path()).unwrap(), "{basename}");
    }
}
