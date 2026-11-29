use super::{
    Declaration,
    Group,
    MANIFEST_FILE_NAME,
    Manifest,
    ManifestError,
};
use pretty_assertions::assert_eq;
use std::{
    collections::BTreeMap,
    fs,
};
use tempfile::TempDir;

fn declaration(specifier: &str, group: Group) -> Declaration {
    Declaration { specifier: specifier.to_string(), group }
}

fn load(text: &str) -> Result<Manifest, ManifestError> {
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join(MANIFEST_FILE_NAME), text).unwrap();
    Manifest::load(temp.path())
}

#[test]
fn a_missing_manifest_is_empty() {
    let temp = TempDir::new().unwrap();
    assert_eq!(Manifest::load(temp.path()).unwrap(), Manifest::default());
}

#[test]
fn keeps_a_version_that_yaml_would_read_as_a_number() {
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join(MANIFEST_FILE_NAME), "packages:\n  - python@3.10\n  - jq\n")
        .unwrap();
    let packages = Manifest::load(temp.path()).unwrap().packages();
    let expected = [("jq", "latest"), ("python", "3.10")];
    assert_eq!(
        packages,
        expected
            .map(|(name, version)| (name.to_string(), declaration(version, Group::Runtime)))
            .into(),
    );
}

#[test]
fn add_replaces_the_entry_of_the_same_package() {
    let temp = TempDir::new().unwrap();
    let mut manifest = Manifest::default();
    manifest.add("python@3.11", Group::Runtime).unwrap();
    manifest.add("jq", Group::Runtime).unwrap();
    manifest.add("python@3.12", Group::Runtime).unwrap();
    manifest.save(temp.path()).unwrap();

    let text = fs::read_to_string(temp.path().join(MANIFEST_FILE_NAME)).unwrap();
    assert_eq!(text, "packages:\n- jq\n- python@3.12\n");
    assert_eq!(Manifest::load(temp.path()).unwrap(), manifest);
}

#[test]
fn rejects_an_entry_that_is_not_a_package() {
    let mut manifest = Manifest::default();
    for spec in ["", "@1.0", "python@", "a/b", "name with space"] {
        let error = manifest.add(spec, Group::Runtime).unwrap_err();
        assert!(matches!(error, ManifestError::InvalidSpec { .. }), "{spec:?}: {error}");
    }
    assert_eq!(manifest.packages(), BTreeMap::new());
}

#[test]
fn rejects_an_unknown_key() {
    let temp = TempDir::new().unwrap();
    fs::write(temp.path().join(MANIFEST_FILE_NAME), "dependencies: []\n").unwrap();
    let error = Manifest::load(temp.path()).unwrap_err();
    assert!(matches!(error, ManifestError::Invalid { .. }), "{error}");
}

#[test]
fn add_moves_a_package_to_the_group_it_is_added_to() {
    let temp = TempDir::new().unwrap();
    let mut manifest = Manifest::default();
    manifest.add("gcc", Group::Runtime).unwrap();
    manifest.add("nodejs@22", Group::Runtime).unwrap();
    manifest.add("gcc@14", Group::Development).unwrap();
    manifest.save(temp.path()).unwrap();

    let text = fs::read_to_string(temp.path().join(MANIFEST_FILE_NAME)).unwrap();
    assert_eq!(text, "packages:\n- nodejs@22\ndevPackages:\n- gcc@14\n");
    let expected = [
        ("gcc", declaration("14", Group::Development)),
        ("nodejs", declaration("22", Group::Runtime)),
    ];
    assert_eq!(
        Manifest::load(temp.path()).unwrap().packages(),
        expected
            .map(|(name, declaration)| (name.to_string(), declaration))
            .into(),
    );
}

#[test]
fn rejects_a_package_listed_twice() {
    for text in ["packages: [jq, jq@1.7]\n", "packages: [jq]\ndevPackages: [jq]\n"] {
        let error = load(text).unwrap_err();
        assert!(
            matches!(&error, ManifestError::DuplicatePackage { name } if name == "jq"),
            "{error}",
        );
    }
}

#[test]
fn keeps_variables_that_name_listed_packages() {
    let text = "packages: [cacert]\nenv:\n  SSL_CERT_FILE: ${cacert}/etc/ssl/certs/ca-bundle.crt\n";
    let manifest = load(text).unwrap();
    let expected =
        [("SSL_CERT_FILE".to_string(), "${cacert}/etc/ssl/certs/ca-bundle.crt".to_string())];
    assert_eq!(manifest.env(), &expected.into());
}

#[test]
fn rejects_a_variable_it_cannot_set() {
    for name in ["PATH", "'A=B'", "''"] {
        let error = load(&format!("env:\n  {name}: value\n")).unwrap_err();
        assert!(matches!(error, ManifestError::InvalidVariable { .. }), "{name}: {error}");
    }
}

#[test]
fn rejects_a_variable_whose_value_names_no_listed_package() {
    let error = load("packages: [jq]\nenv:\n  CERTS: ${cacert}/etc\n").unwrap_err();
    assert_eq!(
        error.to_string(),
        "CERTS in pnpz.yaml names the package cacert, which the manifest does not list",
    );
    let error = load("packages: [jq]\nenv:\n  CERTS: ${jq\n").unwrap_err();
    assert!(matches!(error, ManifestError::InvalidValue { .. }), "{error}");
}
