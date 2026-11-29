use super::{
    Declaration,
    Group,
    MANIFEST_FILE_NAME,
    Manifest,
    ManifestError,
    Origin,
};
use pretty_assertions::assert_eq;
use std::{
    collections::BTreeMap,
    fs,
};
use tempfile::TempDir;

fn declaration(specifier: &str, group: Group) -> Declaration {
    Declaration { specifier: specifier.to_string(), group, origin: Origin::Nixpkgs }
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

const ARCHIVE_ENTRY: &str = "\
- name: ffmpeg
  version: 8.1.2-9
  archives:
    x86_64-linux:
      url: https://example.com/ffmpeg-linux64.tar.xz
      sha256: 00000000000000000000000000000000000000000000000000000000000000ab
";

#[test]
fn reads_a_package_that_comes_from_an_archive() {
    let manifest = load(&format!("packages:\n- jq\ndevPackages:\n{ARCHIVE_ENTRY}")).unwrap();
    let packages = manifest.packages();
    let Declaration { specifier, group, origin } = &packages["ffmpeg"];
    assert_eq!((specifier.as_str(), *group), ("8.1.2-9", Group::Development));
    let Origin::Archives(archives) = origin else { panic!("{origin:?}") };
    let archive = &archives["x86_64-linux"];
    assert_eq!(archive.url, "https://example.com/ffmpeg-linux64.tar.xz");
    assert_eq!(archive.sha256.to_string(), format!("{}ab", "0".repeat(62)));
    assert_eq!(packages["jq"], declaration("latest", Group::Runtime));
}

#[test]
fn writes_an_archive_package_the_way_it_reads_it() {
    let temp = TempDir::new().unwrap();
    let text = format!("packages:\n{ARCHIVE_ENTRY}- zlib\n");
    let mut manifest = load(&text).unwrap();
    manifest.add("jq", Group::Runtime).unwrap();
    manifest.save(temp.path()).unwrap();
    let saved = fs::read_to_string(temp.path().join(MANIFEST_FILE_NAME)).unwrap();
    assert_eq!(saved, format!("packages:\n{ARCHIVE_ENTRY}- jq\n- zlib\n"));
}

#[test]
fn add_replaces_an_archive_package_of_the_same_name() {
    let mut manifest = load(&format!("packages:\n{ARCHIVE_ENTRY}")).unwrap();
    manifest.add("ffmpeg@7", Group::Runtime).unwrap();
    let expected = [("ffmpeg".to_string(), declaration("7", Group::Runtime))];
    assert_eq!(manifest.packages(), expected.into());
}

#[test]
fn a_variable_may_name_an_archive_package() {
    let text = format!("packages:\n{ARCHIVE_ENTRY}env:\n  FFMPEG: ${{ffmpeg}}/bin/ffmpeg\n");
    load(&text).unwrap();
}

#[test]
fn rejects_an_archive_package_it_cannot_name_a_store_path_after() {
    for (from, to) in [("name: ffmpeg", "name: ff/mpeg"), ("version: 8.1.2-9", "version: 8 1")] {
        let error = load(&format!("packages:\n{}", ARCHIVE_ENTRY.replace(from, to))).unwrap_err();
        assert!(matches!(error, ManifestError::InvalidArchivePackage { .. }), "{to}: {error}");
    }
}

#[test]
fn rejects_a_malformed_archive_package() {
    let malformed = [
        ("sha256: 00", "sha256: zz"),
        ("      url:", "      mirror: https://example.com\n      url:"),
        ("  version: 8.1.2-9\n", ""),
    ];
    for (from, to) in malformed {
        let text = format!("packages:\n{}", ARCHIVE_ENTRY.replacen(from, to, 1));
        let error = load(&text).unwrap_err();
        assert!(matches!(error, ManifestError::Invalid { .. }), "{to:?}: {error}");
        assert!(error.to_string().contains("`name`, `version`, and `archives`"), "{error}");
    }
}

#[test]
fn rejects_an_archive_package_that_is_also_listed_by_name() {
    let error = load(&format!("packages:\n- ffmpeg@8\n{ARCHIVE_ENTRY}")).unwrap_err();
    assert!(matches!(error, ManifestError::DuplicatePackage { .. }), "{error}");
}
