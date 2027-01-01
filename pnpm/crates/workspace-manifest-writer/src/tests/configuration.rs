use super::{
    run_config_dep,
    run_ignore_ghsas,
    run_patched_deps_path,
};
use crate::WORKSPACE_MANIFEST_FILENAME;
use std::fs;
use tempfile::TempDir;

#[test]
fn config_dependency_creates_block_when_absent() {
    let out = run_config_dep(None, "@pnpm.e2e/foo", "1.0.0");
    assert_eq!(out, "configDependencies:\n  '@pnpm.e2e/foo': 1.0.0\n");
}

#[test]
fn config_dependency_added_to_existing_block() {
    let original = "configDependencies:\n  '@pnpm.e2e/bar': 2.0.0\n";
    let out = run_config_dep(Some(original), "@pnpm.e2e/foo", "1.0.0");
    assert_eq!(out, "configDependencies:\n  '@pnpm.e2e/bar': 2.0.0\n  '@pnpm.e2e/foo': 1.0.0\n");
}

#[test]
fn config_dependencies_batch_updates_all_entries_in_one_manifest() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&path, "# preserved comment\nconfigDependencies:\n  existing-package: 0.1.0\n")
        .expect("seed manifest");

    crate::set_config_dependencies(
        dir.path(),
        [("@pnpm.e2e/foo", "1.0.0"), ("@pnpm.e2e/bar", "2.0.0")],
    )
    .expect("batch update succeeds");

    let out = fs::read_to_string(path).expect("read updated manifest");
    assert_eq!(
        out,
        "# preserved comment\nconfigDependencies:\n  '@pnpm.e2e/bar': 2.0.0\n  '@pnpm.e2e/foo': 1.0.0\n  existing-package: 0.1.0\n",
    );
}

#[test]
fn config_dependency_upserts_existing_entry() {
    let original = "configDependencies:\n  '@pnpm.e2e/foo': 1.0.0\n";
    let out = run_config_dep(Some(original), "@pnpm.e2e/foo", "2.0.0");
    assert_eq!(out, "configDependencies:\n  '@pnpm.e2e/foo': 2.0.0\n");
}

#[test]
fn config_dependency_preserves_other_keys_and_comments() {
    let original = "# top comment\nstoreDir: ../store\n";
    let out = run_config_dep(Some(original), "pnpm-plugin-x", "1.2.3");
    assert!(out.contains("# top comment"), "comment preserved");
    assert!(out.contains("storeDir: ../store"), "existing key preserved");
    assert!(out.contains("configDependencies:\n  pnpm-plugin-x: 1.2.3"), "block appended");
}

#[test]
fn config_dependency_noop_when_unchanged_returns_false() {
    use crate::{
        edit,
        model::Manifest,
    };

    let original = "configDependencies:\n  '@pnpm.e2e/foo': 1.0.0\n";

    let mut manifest = Manifest::parse(Some(original)).unwrap();
    assert!(
        !edit::add_config_dependencies(&mut manifest, [("@pnpm.e2e/foo", "1.0.0")]).unwrap(),
        "re-adding the same specifier should report no change",
    );

    let mut manifest = Manifest::parse(Some(original)).unwrap();
    assert!(
        edit::add_config_dependencies(&mut manifest, [("@pnpm.e2e/foo", "2.0.0")]).unwrap(),
        "changing the specifier should report a change",
    );
}

#[test]
fn patched_dependency_removes_manifest_when_last_setting_is_removed() {
    let original = "patchedDependencies:\n  is-positive@1.0.0: patches/is-positive@1.0.0.patch\n";
    let (_dir, path) = run_patched_deps_path(Some(original), &[]);

    assert!(!path.exists(), "empty pnpm-workspace.yaml should be removed");
}

/// pnpm 13 does not read `auditConfig`, so a new list is the canonical one.
#[test]
fn audit_block_is_created() {
    let out = run_ignore_ghsas(None, &["GHSA-aaaa-bbbb-cccc"]).expect("written");
    assert_eq!(out, "audit:\n  ignore:\n    - GHSA-aaaa-bbbb-cccc\n");
}

#[test]
fn audit_block_with_multiple_ghsas() {
    let out =
        run_ignore_ghsas(None, &["GHSA-aaaa-bbbb-cccc", "GHSA-dddd-eeee-ffff"]).expect("written");
    assert_eq!(out, "audit:\n  ignore:\n    - GHSA-aaaa-bbbb-cccc\n    - GHSA-dddd-eeee-ffff\n");
}

#[test]
fn ignore_ghsas_adds_key_to_existing_audit_block() {
    let original = "audit:\n  level: high\n";
    let out = run_ignore_ghsas(Some(original), &["GHSA-aaaa-bbbb-cccc"]).expect("written");
    assert_eq!(out, "audit:\n  ignore:\n    - GHSA-aaaa-bbbb-cccc\n  level: high\n");
}

#[test]
fn ignore_ghsas_empty_preserves_sibling_audit_config_keys() {
    let original = "auditConfig:\n  ignoreGhsas:\n    - GHSA-aaaa-bbbb-cccc\n  other: keep\n";
    let out = run_ignore_ghsas(Some(original), &[]).expect("written");
    assert_eq!(out, "auditConfig:\n  other: keep\n");
}

#[test]
fn ignore_ghsas_edits_an_inline_flow_audit_config() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&path, "auditConfig: { other: keep, ignoreGhsas: [GHSA-aaaa-bbbb-cccc] }\n")
        .expect("seed");

    crate::set_audit_ignore_ghsas(dir.path(), &["GHSA-dddd-eeee-ffff".to_string()])
        .expect("set_audit_ignore_ghsas succeeds");

    let after = fs::read_to_string(&path).expect("read manifest");
    assert_eq!(after, "auditConfig: { other: keep, ignoreGhsas: [ GHSA-dddd-eeee-ffff ] }\n");
}

#[test]
fn ignore_ghsas_refuses_a_multiline_flow_audit_config() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    // Rebuilding a multi-line flow mapping onto one line would drop the
    // comments between its entries, so the write is refused instead.
    let original = "auditConfig: {\n  ignoreGhsas: [GHSA-aaaa-bbbb-cccc], # pinned\n}\n";
    fs::write(&path, original).expect("seed");

    let err = crate::set_audit_ignore_ghsas(dir.path(), &["GHSA-dddd-eeee-ffff".to_string()])
        .expect_err("must refuse a multi-line inline auditConfig");

    assert!(matches!(err, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    let after = fs::read_to_string(&path).expect("read manifest");
    assert_eq!(after, original);
}

#[test]
fn setting_a_field_after_deleting_the_last_one_keeps_a_single_blank_line() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let original = "cacheDir: ~/cache\n\nstoreDir: ~/store\n";
    fs::write(&path, original).expect("seed manifest");
    let with_field = format!("{original}\nvirtualStoreDir: .pnpm\n");

    for value in [serde_json::json!(".pnpm"), serde_json::Value::Null, serde_json::json!(".pnpm")] {
        crate::update_manifest_field(&path, "virtualStoreDir", &value).expect("update succeeds");
    }

    assert_eq!(fs::read_to_string(&path).expect("file kept"), with_field);
}

#[test]
fn catalog_alias_edits_update_nested_options_and_clear_shadowed_values() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    for catalog in ["{ entries: {}, mode: strict }", "\n  entries: {}\n  mode: strict"] {
        fs::write(&path, format!("catalogMode: prefer\ncatalog: {catalog}\n")).unwrap();
        for (alias, option, value) in
            [("catalogMode", "mode", "manual"), ("saveCatalogName", "defaultSaveTarget", "tools")]
        {
            crate::update_workspace_setting(dir.path(), alias, &serde_json::json!(value)).unwrap();
            let read = || {
                serde_saphyr::from_str::<serde_json::Value>(&fs::read_to_string(&path).unwrap())
                    .unwrap()
            };
            assert_eq!(read()["catalog"][option], value);
            assert!(read().get(alias).is_none());
            crate::update_workspace_setting(dir.path(), alias, &serde_json::Value::Null).unwrap();
            assert!(read()["catalog"].get(option).is_none());
            assert_eq!(read()["catalog"]["entries"], serde_json::json!({}));
        }
    }
}

#[test]
fn updates_and_removes_the_first_setting_without_losing_the_bom() {
    let updated = crate::edit_manifest_field(
        Some("\u{feff}nodeVersion: \"22.0.0\"\npackages: []\n"),
        "nodeVersion",
        &serde_json::json!("24.0.0"),
    )
    .expect("update the first setting");
    let crate::ManifestEdit::Write(updated) = updated else {
        panic!("expected updated manifest");
    };
    assert!(updated.starts_with('\u{feff}'), "{updated:?}");
    let data: serde_json::Value = serde_saphyr::from_str(&updated).expect("parse updated manifest");
    assert_eq!(data, serde_json::json!({"nodeVersion": "24.0.0", "packages": []}));
    assert_eq!(
        crate::edit_manifest_field(Some(&updated), "nodeVersion", &serde_json::Value::Null)
            .expect("remove the setting"),
        crate::ManifestEdit::Write("\u{feff}packages: []\n".to_string()),
    );
}

#[test]
fn update_nested_setting_preserves_comments_globs_and_aliases() {
    use crate::{
        SettingInput,
        update_nested_setting,
    };
    use pnpm_config::YamlConfigTarget;

    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&path, "# header comment\n").expect("seed comment-only manifest");
    update_nested_setting(
        dir.path(),
        YamlConfigTarget::Project,
        "allowBuilds",
        &["esbuild"],
        SettingInput::Plain("true".to_string()),
    )
    .expect("create nested setting in comment-only file");
    let created = fs::read_to_string(&path).expect("read manifest");
    eprintln!("CREATED:\n{created}\n");
    assert_eq!(created, "# header comment\nallowBuilds:\n  esbuild: true\n");

    let seeded = "packages:\n  - 'packages/*'\n  - '!**/test/**'\n# keep\nallowBuilds:\n  esbuild: true\n  sharp: false # pin\n";
    fs::write(&path, seeded).expect("seed multi-section manifest");
    update_nested_setting(
        dir.path(),
        YamlConfigTarget::Project,
        "allowBuilds",
        &["sharp"],
        SettingInput::Plain("true".to_string()),
    )
    .expect("update nested setting");
    let updated = fs::read_to_string(&path).expect("read updated manifest");
    eprintln!("UPDATED:\n{updated}\n");
    assert_eq!(
        updated,
        "packages:\n  - 'packages/*'\n  - '!**/test/**'\n# keep\nallowBuilds:\n  esbuild: true\n  sharp: true # pin\n",
    );

    update_nested_setting(
        dir.path(),
        YamlConfigTarget::Project,
        "allowBuilds",
        &["missing"],
        SettingInput::Json(serde_json::Value::Null),
    )
    .expect("removing missing field is a no-op");
    let unchanged = fs::read_to_string(&path).expect("read unchanged manifest");
    eprintln!("UNCHANGED:\n{unchanged}\n");
    assert_eq!(
        unchanged,
        "packages:\n  - 'packages/*'\n  - '!**/test/**'\n# keep\nallowBuilds:\n  esbuild: true\n  sharp: true # pin\n",
    );
}

#[test]
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "`${PNPM_TEST_UNSET_BRANCH:-true}` is a workspace YAML placeholder"
)]
fn grouped_lockfile_placeholder_shadows_flat_setting_and_accepts_nested_edits() {
    use crate::{
        SettingInput,
        update_nested_setting,
        update_workspace_setting,
    };
    use pnpm_config::YamlConfigTarget;

    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let original = "lockfile:\n  perBranch: ${PNPM_TEST_UNSET_BRANCH:-true}\n";
    fs::write(&path, original).expect("seed manifest");

    let error =
        update_workspace_setting(dir.path(), "gitBranchLockfile", &serde_json::json!(false))
            .expect_err("the placeholder shadows the flat setting");
    assert!(
        matches!(error, crate::UpdateWorkspaceManifestError::ShadowedSetting { .. }),
        "{error:?}",
    );
    assert_eq!(fs::read_to_string(&path).expect("read manifest"), original);

    update_nested_setting(
        dir.path(),
        YamlConfigTarget::Project,
        "lockfile",
        &["perBranch", "enabled"],
        SettingInput::Json(serde_json::Value::Null),
    )
    .expect("delete enabled");
    let deleted: serde_json::Value =
        serde_saphyr::from_str(&fs::read_to_string(&path).expect("read manifest")).unwrap();
    assert_eq!(deleted, serde_json::json!({"lockfile": {"perBranch": {}}}));

    fs::write(&path, original).expect("reset manifest");
    update_nested_setting(
        dir.path(),
        YamlConfigTarget::Project,
        "lockfile",
        &["perBranch", "merge"],
        SettingInput::Plain("true".to_string()),
    )
    .expect("set merge");
    let merged: serde_json::Value =
        serde_saphyr::from_str(&fs::read_to_string(&path).expect("read manifest")).unwrap();
    assert_eq!(
        merged,
        serde_json::json!({"lockfile": {"perBranch": {"enabled": "${PNPM_TEST_UNSET_BRANCH:-true}", "merge": true}}}),
    );
}

#[test]
fn enabled_lockfile_scalar_expands_for_nested_edits() {
    use crate::{
        SettingInput,
        update_nested_setting,
    };
    use pnpm_config::{
        GLOBAL_CONFIG_YAML_FILENAME,
        YamlConfigTarget,
    };

    let dir = TempDir::new().expect("temp dir");
    let read = |path: &std::path::Path| -> serde_json::Value {
        serde_saphyr::from_str(&fs::read_to_string(path).expect("read file")).unwrap()
    };
    let set_shared = |target, key, fields: &[&str]| {
        update_nested_setting(
            dir.path(),
            target,
            key,
            fields,
            SettingInput::Plain("false".to_string()),
        )
    };

    let manifest = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&manifest, "lockfile: true\n").expect("seed manifest");
    set_shared(YamlConfigTarget::Project, "lockfile", &["shared"]).expect("set shared");
    assert_eq!(read(&manifest), serde_json::json!({"lockfile": {"shared": false}}));

    fs::write(&manifest, "lockfile: false\n").expect("seed manifest");
    set_shared(YamlConfigTarget::Project, "lockfile", &["shared"])
        .expect_err("a disabled lockfile stays disabled");
    assert_eq!(read(&manifest), serde_json::json!({"lockfile": false}));

    let global = dir.path().join(GLOBAL_CONFIG_YAML_FILENAME);
    fs::write(&global, "globalPackagesConfig:\n  lockfile: true\n").expect("seed global config");
    set_shared(YamlConfigTarget::Global, "globalPackagesConfig", &["lockfile", "shared"])
        .expect("set shared");
    assert_eq!(
        read(&global),
        serde_json::json!({"globalPackagesConfig": {"lockfile": {"shared": false}}}),
    );
}

#[test]
fn global_packages_grouped_lockfile_per_branch_scalar_expands_for_nested_edits() {
    use crate::{
        SettingInput,
        update_nested_setting,
    };
    use pnpm_config::{
        GLOBAL_CONFIG_YAML_FILENAME,
        YamlConfigTarget,
    };

    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(GLOBAL_CONFIG_YAML_FILENAME);
    let original = "globalPackagesConfig:\n  lockfile:\n    perBranch: true\n";
    fs::write(&path, original).expect("seed global config");

    update_nested_setting(
        dir.path(),
        YamlConfigTarget::Global,
        "globalPackagesConfig",
        &["lockfile", "perBranch", "merge"],
        SettingInput::Plain("true".to_string()),
    )
    .expect("set merge");
    let merged: serde_json::Value =
        serde_saphyr::from_str(&fs::read_to_string(&path).expect("read global config")).unwrap();
    assert_eq!(
        merged,
        serde_json::json!({"globalPackagesConfig": {"lockfile": {"perBranch": {"enabled": true, "merge": true}}}}),
    );

    fs::write(&path, original).expect("reset global config");
    update_nested_setting(
        dir.path(),
        YamlConfigTarget::Global,
        "globalPackagesConfig",
        &["lockfile", "perBranch", "enabled"],
        SettingInput::Json(serde_json::Value::Null),
    )
    .expect("delete enabled");
    let deleted: serde_json::Value =
        serde_saphyr::from_str(&fs::read_to_string(&path).expect("read global config")).unwrap();
    assert_eq!(
        deleted,
        serde_json::json!({"globalPackagesConfig": {"lockfile": {"perBranch": {}}}}),
    );
}

const YAML_1_1_BOOLEAN_WORDS: [&str; 8] = ["on", "off", "yes", "no", "y", "n", "true", "false"];

#[test]
fn setting_edit_keeps_boolean_word_override_selectors() {
    for word in YAML_1_1_BOOLEAN_WORDS {
        let original = format!("packages:\n  - .\noverrides:\n  {word}: 1.0.0\n");
        let updated = crate::edit_manifest_field(
            Some(&original),
            "nodeLinker",
            &serde_json::json!("hoisted"),
        )
        .unwrap_or_else(|error| panic!("{word}: {error}"));
        let crate::ManifestEdit::Write(updated) = updated else {
            panic!("{word}: expected updated manifest");
        };
        eprintln!("{updated}");
        assert_eq!(
            updated,
            format!("packages:\n  - .\nnodeLinker: hoisted\noverrides:\n  {word}: 1.0.0\n"),
        );
    }
}

#[test]
fn updates_a_boolean_word_override_selector() {
    for word in YAML_1_1_BOOLEAN_WORDS {
        for prefix in ["", "  rules:\n  "] {
            let dir = TempDir::new().unwrap();
            let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
            fs::write(&path, format!("overrides:\n{prefix}  {word}: 1.0.0\n")).unwrap();
            crate::set_overrides(dir.path(), [(word, "2.0.0")])
                .unwrap_or_else(|error| panic!("{word}: {error}"));
            let updated = fs::read_to_string(&path).unwrap();
            eprintln!("{updated}");
            assert_eq!(updated, format!("overrides:\n{prefix}  {word}: 2.0.0\n"));
        }
    }
}

#[test]
fn a_null_unused_policy_keeps_the_rules_section() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&path, "overrides:\n  rules:\n    foo: 1.0.0\n  unused: null\n").unwrap();
    crate::set_overrides(dir.path(), [("foo", "2.0.0")]).unwrap();
    let updated = fs::read_to_string(&path).unwrap();
    eprintln!("{updated}");
    assert_eq!(updated, "overrides:\n  rules:\n    foo: 2.0.0\n  unused: null\n");
}
