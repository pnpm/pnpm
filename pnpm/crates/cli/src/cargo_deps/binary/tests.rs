use super::{
    executable_names,
    version_requirement,
};
use std::path::Path;

#[test]
fn the_executables_are_the_bin_targets_of_the_crate() {
    let metadata = r#"{"packages":[
        {"manifest_path":"/build/Cargo.toml","targets":[
            {"name":"demo","kind":["lib"]},
            {"name":"demo-cli","kind":["bin"]},
            {"name":"bench","kind":["bench"]}]},
        {"manifest_path":"/build/member/Cargo.toml","targets":[{"name":"other","kind":["bin"]}]}
    ]}"#;
    assert_eq!(executable_names(metadata, Path::new("/build/Cargo.toml")).unwrap(), ["demo-cli"]);
}

#[test]
fn a_complete_version_names_one_release() {
    let matches = |version_spec: &str, version: &str| {
        version_requirement(version_spec)
            .unwrap()
            .matches(&semver::Version::parse(version).unwrap())
    };
    assert!(matches("6.3.0", "6.3.0"));
    assert!(!matches("6.3.0", "6.4.0"));
    assert!(matches("6.3", "6.4.0"));
    assert!(matches("^6.3.0", "6.4.0"));
}
