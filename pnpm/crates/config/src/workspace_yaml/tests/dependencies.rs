use super::super::WorkspaceSettings;
use crate::Config;
use pretty_assertions::assert_eq;
use std::path::Path;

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
    let map = match settings.patched_dependencies.expect("field present") {
        crate::workspace_yaml::PatchedDependenciesSetting::Flat(map) => map,
        crate::workspace_yaml::PatchedDependenciesSetting::Section(section) => section.rules,
    };
    assert_eq!(
        map.get("lodash@4.17.21").map(crate::workspace_yaml::PatchedDependencySpec::path),
        Some("patches/lodash@4.17.21.patch"),
    );
    assert_eq!(
        map.get("foo@^1.0.0").map(crate::workspace_yaml::PatchedDependencySpec::path),
        Some("patches/foo.patch"),
    );
    assert_eq!(
        map.get("bar").map(crate::workspace_yaml::PatchedDependencySpec::path),
        Some("patches/bar.patch"),
    );
}

#[test]
fn patched_dependencies_absent_yields_none() {
    let yaml = "storeDir: /s\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert!(settings.patched_dependencies.is_none());
}

/// `ignoredOptionalDependencies` parses from yaml as a list of
/// strings and applies onto `Config::ignored_optional_dependencies`
/// verbatim, order preserved, no sorting at apply time (the
/// freshness check sorts before comparison, but `Config` holds the
/// user-supplied order).
#[test]
fn parses_ignored_optional_dependencies_from_yaml_and_applies() {
    let yaml = r"
ignoredOptionalDependencies:
  - 'foo'
  - '@scope/bar'
";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    assert_eq!(
        settings.ignored_optional_dependencies.as_deref(),
        Some(&["foo".to_string(), "@scope/bar".to_string()][..]),
    );

    let mut config = Config::new();
    assert!(config.ignored_optional_dependencies.is_none(), "default is None");
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(
        config.ignored_optional_dependencies.as_deref(),
        Some(&["foo".to_string(), "@scope/bar".to_string()][..]),
    );
}

/// Absent `ignoredOptionalDependencies` leaves the config field at
/// `None` (same convention as `supportedArchitectures`).
#[test]
fn omitting_ignored_optional_dependencies_keeps_default() {
    let yaml = "name: stub\n";
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap_or_default();
    assert!(settings.ignored_optional_dependencies.is_none());

    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(config.ignored_optional_dependencies.is_none());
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

/// `peerDependencyRules` parses its three sub-fields from camelCase
/// yaml and lands on `Config.peer_dependency_rules`.
#[test]
fn parses_peer_dependency_rules_from_yaml_and_applies() {
    let yaml = r#"
peerDependencyRules:
  ignoreMissing:
    - ajv
  allowAny:
    - react
  allowedVersions:
    bbb: "2"
    "xxx>@foo/bar": "2"
"#;
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();

    let mut config = Config::new();
    assert_eq!(
        config.peer_dependency_rules,
        crate::PeerDependencyRules::default(),
        "default is empty",
    );
    settings.apply_to(&mut config, Path::new("/irrelevant"));
    let rules = &config.peer_dependency_rules;
    assert_eq!(rules.ignore_missing.as_deref(), Some(&["ajv".to_string()][..]));
    assert_eq!(rules.allow_any.as_deref(), Some(&["react".to_string()][..]));
    let allowed = rules.allowed_versions.as_ref().expect("allowedVersions set");
    assert_eq!(allowed.get("bbb").map(String::as_str), Some("2"));
    assert_eq!(allowed.get("xxx>@foo/bar").map(String::as_str), Some("2"));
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

#[test]
fn parses_the_prune_policy_for_the_section_and_for_one_patch() {
    use pnpm_patching_config::UnusedPatchPolicy;
    let section =
        "patchedDependencies:\n  unused: prune\n  rules:\n    foo@1.0.0: patches/foo.patch\n";
    let per_patch = "patchedDependencies:\n  foo@1.0.0:\n    path: patches/foo.patch\n    unused: prune\n  bar@1.0.0: patches/bar.patch\n";
    let none = "patchedDependencies:\n  foo@1.0.0: patches/foo.patch\n";

    let [section, per_patch, none] = [section, per_patch, none].map(|yaml| {
        let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
        let mut config = Config::new();
        settings.apply_to(&mut config, Path::new("/irrelevant"));
        config
    });

    assert_eq!(section.unused_patch_policy_of("foo@1.0.0"), UnusedPatchPolicy::Prune);
    assert!(section.prunes_unused_patches());
    assert_eq!(per_patch.unused_patch_policy_of("foo@1.0.0"), UnusedPatchPolicy::Prune);
    assert_eq!(per_patch.unused_patch_policy_of("bar@1.0.0"), UnusedPatchPolicy::Error);
    assert!(per_patch.prunes_unused_patches());
    assert!(!none.prunes_unused_patches());
}

#[test]
fn parses_structured_patched_dependencies_with_unused_and_fixes() {
    let yaml = r#"
patchedDependencies:
  unused: ignore
  rules:
    "lodash@4.17.20":
      path: patches/lodash.patch
      fixes:
        - GHSA-xxxx-xxxx-xxxx
"#;
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let mut config = Config::new();
    settings.apply_to(&mut config, Path::new("/irrelevant"));

    assert_eq!(config.unused_patch_policy, pnpm_patching_config::UnusedPatchPolicy::Ignore);
    assert!(config.allow_unused_patches);
    assert_eq!(
        config.patched_dependencies
            .as_ref()
            .and_then(|m| m.get("lodash@4.17.20"))
            .map(String::as_str),
        Some("patches/lodash.patch"),
    );
    assert_eq!(
        config.patch_fixes.get("lodash@4.17.20").map(Vec::as_slice),
        Some(&["GHSA-xxxx-xxxx-xxxx".to_string()][..]),
    );

    // Retained shorthand keeps existing metadata; explicit `fixes: []` revokes it.
    let hook_update = r#"
patchedDependencies:
  "lodash@4.17.20": patches/lodash.patch
"#;
    let hook_settings: WorkspaceSettings = serde_saphyr::from_str(hook_update).unwrap();
    hook_settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert_eq!(
        config.patch_fixes.get("lodash@4.17.20").map(Vec::as_slice),
        Some(&["GHSA-xxxx-xxxx-xxxx".to_string()][..]),
    );

    let revoke_update = r#"
patchedDependencies:
  "lodash@4.17.20":
    path: patches/lodash.patch
    fixes: []
"#;
    let revoke_settings: WorkspaceSettings = serde_saphyr::from_str(revoke_update).unwrap();
    revoke_settings.apply_to(&mut config, Path::new("/irrelevant"));
    assert!(!config.patch_fixes.contains_key("lodash@4.17.20"));
}

#[test]
fn parses_boolean_word_keys_in_patched_dependencies_rules_and_flat() {
    for word in ["on", "off", "yes", "no", "y", "n", "true", "false"] {
        for prefix in ["", "  unused: ignore\n"] {
            let section_yaml = format!(
                "patchedDependencies:\n{prefix}  rules:\n    {word}: patches/{word}.patch\n",
            );
            let settings: WorkspaceSettings = serde_saphyr::from_str(&section_yaml)
                .unwrap_or_else(|err| panic!("section {word}: {err}"));
            let section = settings.patched_dependencies.expect("patchedDependencies present");
            assert_eq!(
                section
                    .section()
                    .expect("section form")
                    .rules
                    .get(word)
                    .map(crate::workspace_yaml::PatchedDependencySpec::path),
                Some(format!("patches/{word}.patch").as_str()),
            );

            let detailed_yaml = format!(
                "patchedDependencies:\n{prefix}  rules:\n    {word}:\n      path: patches/{word}.patch\n      fixes: [GHSA-xxxx-xxxx-xxxx]\n",
            );
            let detailed_settings: WorkspaceSettings = serde_saphyr::from_str(&detailed_yaml)
                .unwrap_or_else(|err| panic!("detailed {word}: {err}"));
            assert_eq!(
                detailed_settings.patched_dependencies
                    .expect("patchedDependencies present")
                    .section()
                    .expect("section form")
                    .rules
                    .get(word)
                    .map(crate::workspace_yaml::PatchedDependencySpec::path),
                Some(format!("patches/{word}.patch").as_str()),
            );
        }

        let flat_yaml = format!("patchedDependencies:\n  {word}: patches/{word}.patch\n");
        let flat_settings: WorkspaceSettings =
            serde_saphyr::from_str(&flat_yaml).unwrap_or_else(|err| panic!("flat {word}: {err}"));
        let crate::workspace_yaml::PatchedDependenciesSetting::Flat(flat) =
            flat_settings.patched_dependencies.expect("patchedDependencies present")
        else {
            panic!("expected flat patchedDependencies for {word}");
        };
        assert_eq!(
            flat.get(word).map(crate::workspace_yaml::PatchedDependencySpec::path),
            Some(format!("patches/{word}.patch").as_str()),
        );
    }
}

#[test]
fn parses_detailed_package_named_rules_in_patched_dependencies() {
    let yaml = concat!(
        "patchedDependencies:\n",
        "  rules:\n",
        "    path: patches/rules.patch\n",
        "    fixes:\n",
        "      - GHSA-1111-2222-3333\n",
        "  unused: patches/unused.patch\n",
    );
    let settings: WorkspaceSettings = serde_saphyr::from_str(yaml).unwrap();
    let crate::workspace_yaml::PatchedDependenciesSetting::Flat(flat) =
        settings.patched_dependencies.expect("patchedDependencies present")
    else {
        panic!("expected flat patchedDependencies");
    };
    assert_eq!(
        flat.get("rules").map(crate::workspace_yaml::PatchedDependencySpec::path),
        Some("patches/rules.patch"),
    );
    assert_eq!(
        flat.get("unused").map(crate::workspace_yaml::PatchedDependencySpec::path),
        Some("patches/unused.patch"),
    );
}
