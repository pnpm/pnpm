use super::{
    package_is_placed,
    staged_marker,
    staged_package_is_placed,
};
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

#[test]
fn the_staged_package_tells_which_manifest_proves_a_placement() {
    for basename in ["package.json5", "package.yaml"] {
        let root = tempfile::tempdir().unwrap();
        let (staged, target) = (root.path().join("staged"), root.path().join("target"));
        for dir in [&staged, &target] {
            fs::create_dir(dir).unwrap();
        }
        fs::write(staged.join(basename), "{}").unwrap();
        assert!(!staged_package_is_placed(&target, &staged_marker(&staged)).unwrap(), "{basename}");
        fs::write(target.join(basename), "{}").unwrap();
        assert!(staged_package_is_placed(&target, &staged_marker(&staged)).unwrap(), "{basename}");

        fs::write(staged.join("package.json"), "{}").unwrap();
        assert!(
            !staged_package_is_placed(&target, &staged_marker(&staged)).unwrap(),
            "{basename} is not the marker of a package that ships package.json",
        );
    }
}
