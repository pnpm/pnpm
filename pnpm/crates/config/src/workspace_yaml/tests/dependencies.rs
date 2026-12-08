use super::{
    Config,
    Path,
    WorkspaceSettings,
    assert_eq,
};

/// `patchedDependencies` in `pnpm-workspace.yaml` is a string→string
/// map where keys carry an optional `@version` suffix and values are
/// patch-file paths. This test guards the
/// deserialization shape only, the camelCase rename, optionality,
/// and value-as-string-path.
#[test]
fn parses_patched_dependencies_from_yaml() {
    let yaml = r#"
patchedDependencies:
  "lodash@4.17.21": patches/lodash@4.17.21.patch
  "foo@^1.0.0": patches/foo.patch
  bar: patches/bar.patch
"#;
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let map = settings.patched_dependencies.expect("field present");
    assert_eq!(map.get("lodash@4.17.21").map(String::as_str), Some("patches/lodash@4.17.21.patch"));
    assert_eq!(map.get("foo@^1.0.0").map(String::as_str), Some("patches/foo.patch"));
    assert_eq!(map.get("bar").map(String::as_str), Some("patches/bar.patch"));
}

#[test]
fn patched_dependencies_absent_yields_none() {
    let yaml = "storeDir: /s\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert!(settings.patched_dependencies.is_none());
}

/// `externalDependencies` deserializes as a flat list of names.
/// Yaml-empty / missing keeps the `Config` field at its
/// `BTreeSet::default()` empty value.
#[test]
fn parses_external_dependencies_from_yaml_and_applies() {
    let yaml = r"
externalDependencies:
  - bit-bin
  - some-other-external
";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let raw = settings.external_dependencies.clone().expect("field present");
    assert!(raw.contains("bit-bin") && raw.contains("some-other-external"));

    let mut config = Config::new();
    assert!(config.external_dependencies.is_empty(), "default is empty");
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(config.external_dependencies.contains("bit-bin"));
    assert!(config.external_dependencies.contains("some-other-external"));
}

/// `allowedDeprecatedVersions` is a `name → semver-range` map parsed
/// from camelCase yaml and applied verbatim onto `Config`.
#[test]
fn parses_allowed_deprecated_versions_from_yaml_and_applies() {
    let yaml = r#"
allowedDeprecatedVersions:
  request: "^2.88.0"
  lodash: "<5.0.0"
"#;
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();

    let mut config = Config::new();
    assert!(config.allowed_deprecated_versions.is_empty(), "default is empty");
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(
        config.allowed_deprecated_versions.get("request").map(String::as_str),
        Some("^2.88.0"),
    );
    assert_eq!(
        config.allowed_deprecated_versions.get("lodash").map(String::as_str),
        Some("<5.0.0"),
    );
}

#[test]
fn parses_gh_release_tools_from_yaml_and_applies() {
    let yaml = r"
ghReleaseTools:
  acme/kit:
    version_prefix: kit-
    asset: kit-{{.Arch}}-{{.OS}}
    files:
      - name: kit
        src: bin/kit
    overrides:
      - goos: windows
        format: zip
";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::new();
    assert_eq!(config.gh_release_tools, None);
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    let tools = config.gh_release_tools.expect("ghReleaseTools applied");
    let kit = &tools["acme/kit"];
    assert_eq!(kit.version_prefix.as_deref(), Some("kit-"));
    assert_eq!(kit.asset.as_deref(), Some("kit-{{.Arch}}-{{.OS}}"));
    assert_eq!(kit.files.as_ref().unwrap()[0].src.as_deref(), Some("bin/kit"));
    assert_eq!(kit.overrides.as_ref().unwrap()[0].format.as_deref(), Some("zip"));
}

#[test]
fn empty_gh_release_tools_map_collapses_to_none() {
    let settings: WorkspaceSettings = serde_saphyr::from_str("ghReleaseTools: {}\n").unwrap();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(config.gh_release_tools, None);
}

/// A `gh-release:` tool downloads only from its own repository's release.
#[test]
fn gh_release_tools_refuses_a_field_that_names_another_source() {
    let yaml = "ghReleaseTools:\n  acme/kit:\n    url: https://example.com/kit.tar.gz\n";
    let error = serde_saphyr::from_str::<WorkspaceSettings>(yaml).unwrap_err();
    assert!(error.to_string().contains("unknown field `url`"), "{error}");
}
