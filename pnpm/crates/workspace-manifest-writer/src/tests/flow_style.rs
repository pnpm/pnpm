use super::{
    catalogs,
    overrides,
    project,
    run,
    run_age_excludes,
    run_allow_builds,
    run_cleanup,
    run_config_dep,
    run_ignore_ghsas,
    run_overrides,
    run_patched_deps,
    run_remove_overrides,
    run_scaffold_allow_builds,
};
use crate::{
    UpdateWorkspaceManifestOptions,
    WORKSPACE_MANIFEST_FILENAME,
    update_workspace_manifest,
};
use std::fs;
use tempfile::TempDir;

#[test]
fn catalog_entry_is_added_to_a_flow_mapping() {
    let out =
        run(Some("catalog: { foo: ^1.0.0 }\n"), &catalogs(&[("default", &[("bar", "^2.0.0")])]));
    assert_eq!(out.as_deref(), Some("catalog: { bar: ^2.0.0, foo: ^1.0.0 }\n"));
}

#[test]
fn catalog_entry_is_updated_in_a_flow_mapping() {
    let out = run(
        Some("catalog: { foo: ^1.0.0 } # pins\n"),
        &catalogs(&[("default", &[("foo", "^2.0.0")])]),
    );
    assert_eq!(out.as_deref(), Some("catalog: { foo: ^2.0.0 } # pins\n"));
}

#[test]
fn named_catalog_entry_is_added_to_a_nested_flow_mapping() {
    let out = run(
        Some("catalogs: { myCatalog: { foo: ^1.0.0 } }\n"),
        &catalogs(&[("myCatalog", &[("bar", "^2.0.0")])]),
    );
    assert_eq!(out.as_deref(), Some("catalogs: { myCatalog: { bar: ^2.0.0, foo: ^1.0.0 } }\n"));
}

#[test]
fn a_new_named_catalog_is_added_to_a_flow_catalogs_mapping() {
    let out = run(
        Some("catalogs: { myCatalog: { foo: ^1.0.0 } }\n"),
        &catalogs(&[("newCatalog", &[("bar", "^2.0.0")])]),
    );
    assert_eq!(
        out.as_deref(),
        Some("catalogs: { myCatalog: { foo: ^1.0.0 }, newCatalog: { bar: ^2.0.0 } }\n"),
    );
}

#[test]
fn config_dependency_is_added_to_a_flow_mapping() {
    let out = run_config_dep(Some("configDependencies: { foo: 1.0.0 }\n"), "bar", "2.0.0");
    assert_eq!(out, "configDependencies: { bar: 2.0.0, foo: 1.0.0 }\n");
}

#[test]
fn allow_build_is_added_to_a_flow_mapping() {
    let out = run_allow_builds(Some("allowBuilds: { foo: true }\n"), &[("bar", false)]);
    assert_eq!(
        out.as_deref(),
        Some("allowBuilds: { foo: true }\npermissions:\n  bar:\n    build: false\n"),
    );
}

#[test]
fn allow_build_is_updated_in_a_flow_mapping() {
    let out = run_allow_builds(Some("allowBuilds: { foo: true }\n"), &[("foo", false)]);
    assert_eq!(out.as_deref(), Some("permissions:\n  foo:\n    build: false\n"));
}

#[test]
fn undecided_allow_build_is_added_alongside_legacy_flow_mapping() {
    let out = run_scaffold_allow_builds(Some("allowBuilds: { foo: true }\n"), &["bar"]);
    assert_eq!(
        out.as_deref(),
        Some(
            "allowBuilds: { foo: true }\npermissions:\n  bar:\n    build: set this to true or false\n"
        ),
    );
}

#[test]
fn undecided_allow_build_leaves_a_decided_flow_entry_alone() {
    let original = "allowBuilds: { foo: true }\n";
    let out = run_scaffold_allow_builds(Some(original), &["foo"]);
    assert_eq!(out.as_deref(), Some(original));
}

#[test]
fn scaffold_allow_builds_is_noop_for_decided_names_even_with_flow_permissions() {
    let original =
        "allowBuilds:\n  foo: set this to true or false\npermissions: { bar: { build: true } }\n";
    let out = run_scaffold_allow_builds(Some(original), &["foo", "bar"]);
    assert_eq!(out.as_deref(), Some(original));
}

#[test]
fn patched_dependency_is_added_to_a_flow_mapping() {
    let out = run_patched_deps(
        Some("patchedDependencies: { foo: patches/foo.patch }\n"),
        &[("foo", "patches/foo.patch"), ("bar", "patches/bar.patch")],
    );
    assert_eq!(out, "patchedDependencies: { bar: patches/bar.patch, foo: patches/foo.patch }\n");
}

#[test]
fn omitted_patched_dependency_is_dropped_from_a_flow_mapping() {
    let out = run_patched_deps(
        Some("patchedDependencies: { foo: patches/foo.patch, bar: patches/bar.patch }\n"),
        &[("bar", "patches/bar.patch")],
    );
    assert_eq!(out, "patchedDependencies: { bar: patches/bar.patch }\n");
}

#[test]
fn minimum_release_age_excludes_stay_a_flow_sequence() {
    let out = run_age_excludes(
        Some("minimumReleaseAgeExclude: [foo@1.0.0]\n"),
        &["foo@1.0.0", "bar@2.0.0"],
    );
    assert_eq!(out.as_deref(), Some("minimumReleaseAgeExclude: [ foo@1.0.0, bar@2.0.0 ]\n"));
}

#[test]
fn minimum_release_age_excludes_flow_sequence_uses_double_quotes_when_dominant() {
    let out = run_age_excludes(
        Some("trustPolicy: \"no-downgrade\"\nminimumReleaseAgeExclude: [\"@scope/foo@1.0.0\"]\n"),
        &["@scope/foo@1.0.0", "@scope/bar@2.0.0"],
    );
    assert_eq!(
        out.as_deref(),
        Some(
            "trustPolicy: \"no-downgrade\"\nminimumReleaseAgeExclude: [ \"@scope/foo@1.0.0\", \"@scope/bar@2.0.0\" ]\n",
        ),
    );
}

#[test]
fn ignore_ghsas_stay_a_flow_sequence_under_a_block_audit() {
    let out = run_ignore_ghsas(
        Some("audit:\n  ignore: [GHSA-aaaa-bbbb-cccc, GHSA-dddd-eeee-ffff]\n"),
        &["GHSA-gggg-hhhh-iiii"],
    );
    assert_eq!(out.as_deref(), Some("audit:\n  ignore: [ GHSA-gggg-hhhh-iiii ]\n"));
}

#[test]
fn ignore_ghsas_are_added_to_a_flow_audit_block() {
    let out = run_ignore_ghsas(Some("audit: {}\n"), &["GHSA-aaaa-bbbb-cccc"]);
    assert_eq!(out.as_deref(), Some("audit: { ignore: [ GHSA-aaaa-bbbb-cccc ] }\n"));
}

/// `pnpm config delete` leaves an emptied mapping as `{}` below its key.
#[test]
fn catalog_entries_are_written_to_a_flow_mapping_below_its_key() {
    for (original, expected) in [
        ("catalog:\n  {}\n", "catalog:\n  { foo: ^1.0.0 }\n"),
        (
            "catalog:\n  { bar: ^2.0.0 } # pins\n",
            "catalog:\n  { bar: ^2.0.0, foo: ^1.0.0 } # pins\n",
        ),
        ("catalog:\n  { foo: ^0.1.0 }\n", "catalog:\n  { foo: ^1.0.0 }\n"),
        (
            "catalog: # shared\n\n  # none yet\n  {}\npackages: []\n",
            "catalog: # shared\n\n  # none yet\n  { foo: ^1.0.0 }\npackages: []\n",
        ),
        ("catalog:\r\n  {}\r\n", "catalog:\r\n  { foo: ^1.0.0 }\r\n"),
    ] {
        let out = run(Some(original), &catalogs(&[("default", &[("foo", "^1.0.0")])]));
        assert_eq!(out.as_deref(), Some(expected), "original: {original:?}");
    }
}

#[test]
fn named_catalog_entries_are_written_to_a_flow_mapping_below_its_key() {
    for (original, expected) in [
        ("catalogs:\n  {}\n", "catalogs:\n  { tools: { foo: ^1.0.0 } }\n"),
        ("catalogs:\n  tools:\n    {}\n", "catalogs:\n  tools:\n    { foo: ^1.0.0 }\n"),
    ] {
        let out = run(Some(original), &catalogs(&[("tools", &[("foo", "^1.0.0")])]));
        assert_eq!(out.as_deref(), Some(expected), "original: {original:?}");
    }
}

#[test]
fn every_mapping_setting_is_written_to_a_flow_mapping_below_its_key() {
    let permissions = run_allow_builds(Some("permissions:\n  {}\n"), &[("foo", true)]);
    assert_eq!(permissions.as_deref(), Some("permissions:\n  { foo: { build: true } }\n"));

    let overridden = run_overrides(Some("overrides:\n  {}\n"), &overrides(&[("foo", "1.0.0")]));
    assert_eq!(overridden.as_deref(), Some("overrides:\n  { foo: 1.0.0 }\n"));

    let config_deps = run_config_dep(Some("configDependencies:\n  {}\n"), "foo", "1.0.0");
    assert_eq!(config_deps, "configDependencies:\n  { foo: 1.0.0 }\n");

    let patched =
        run_patched_deps(Some("patchedDependencies:\n  {}\n"), &[("foo", "patches/foo.patch")]);
    assert_eq!(patched, "patchedDependencies:\n  { foo: patches/foo.patch }\n");

    let ignored = run_ignore_ghsas(Some("audit:\n  {}\n"), &["GHSA-aaaa-bbbb-cccc"]);
    assert_eq!(ignored.as_deref(), Some("audit:\n  { ignore: [ GHSA-aaaa-bbbb-cccc ] }\n"));
}

#[test]
fn an_override_is_removed_from_a_flow_mapping_below_its_key() {
    let out = run_remove_overrides(Some("overrides:\n  { foo: 1.0.0, bar: 2.0.0 }\n"), &["foo"]);
    assert_eq!(out.as_deref(), Some("overrides:\n  { bar: 2.0.0 }\n"));
}

#[test]
fn an_aliased_list_in_a_flow_mapping_below_its_key_is_kept() {
    for list in ["&ids [ GHSA-aaaa-bbbb-cccc ]", "!!seq &ids [ GHSA-aaaa-bbbb-cccc ]"] {
        let original = format!(
            "patchedDependencies:\n  {{ a: {{ path: a.patch, fixes: {list} }}, b: b.patch }}\naudit: {{ ignore: *ids }}\n",
        );
        let out = run_patched_deps(Some(&original), &[("b", "b.patch")]);
        assert_eq!(out, original);
    }
}

#[test]
fn an_aliased_mapping_in_a_flow_mapping_below_its_key_is_kept() {
    let original = "catalogs:\n  { old: &pins { foo: 1.0.0 }, tools: *pins }\n";
    let consumer = project(serde_json::json!({ "dependencies": { "foo": "catalog:tools" } }));
    let out = run_cleanup(Some(original), None, &[&consumer]);
    assert_eq!(out.as_deref(), Some(original));
}

/// The flow reader takes the text between two apostrophes for a quoted scalar.
#[test]
fn a_flow_mapping_below_its_key_that_would_be_misread_is_kept() {
    let original = "overrides:\n  { a: link:../a's, b: 1.0.0, c: link:../c's }\n";
    let out = run_remove_overrides(Some(original), &["a"]);
    assert_eq!(out.as_deref(), Some(original));
}

#[test]
fn a_flow_mapping_below_its_key_with_misread_scalar_boundaries_is_kept() {
    let original =
        "overrides:\n  { a: link:../a's, b: 'link:../b, b: fake, c: fake', c: link:../c's }\n";
    let out = run_remove_overrides(Some(original), &["c"]);
    assert_eq!(out.as_deref(), Some(original));
}

#[test]
fn removing_an_anchored_scalar_from_a_flow_mapping_below_its_key_moves_the_anchor() {
    let original = "overrides:\n  { a: &version 1.0.0, b: 2.0.0 }\npeerVersion: *version\n";
    let out = run_remove_overrides(Some(original), &["a"]);
    assert_eq!(out.as_deref(), Some("overrides:\n  { b: 2.0.0 }\npeerVersion: &version 1.0.0\n"));
}

#[test]
fn text_that_would_split_a_flow_collection_is_quoted() {
    const URL: &str = "https://example.test/foo,bar.tgz";

    for original in ["catalog: {}\n", "catalog:\n  {}\n"] {
        let out = run(Some(original), &catalogs(&[("default", &[("foo", URL)])]));
        let expected = original.replace("{}", &format!("{{ foo: '{URL}' }}"));
        assert_eq!(out.as_deref(), Some(expected.as_str()), "original: {original:?}");
    }

    let named = run(Some("catalogs: {}\n"), &catalogs(&[("a]b", &[("foo", URL)])]));
    assert_eq!(named, Some(format!("catalogs: {{ 'a]b': {{ foo: '{URL}' }} }}\n")));

    let overridden =
        run_overrides(Some("overrides: {}\n"), &overrides(&[("a,b", "link:../it's{c}")]));
    assert_eq!(overridden.as_deref(), Some("overrides: { 'a,b': 'link:../it''s{c}' }\n"));

    let patched =
        run_patched_deps(Some("patchedDependencies: {}\n"), &[("foo", "patches/a,b.patch")]);
    assert_eq!(patched, "patchedDependencies: { foo: 'patches/a,b.patch' }\n");

    for original in ["audit: {}\n", "audit: { ignore: [] }\n"] {
        let ignored = run_ignore_ghsas(Some(original), &["a,b"]);
        assert_eq!(ignored.as_deref(), Some("audit: { ignore: [ 'a,b' ] }\n"));
    }
}

#[test]
fn a_multiline_flow_mapping_is_refused_rather_than_flattened() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let original = "allowBuilds: {\n  foo: true, # decided\n}\n";
    fs::write(&path, original).expect("seed manifest");

    let err = crate::set_allow_builds(dir.path(), [("bar", true)])
        .expect_err("must refuse a multi-line inline allowBuilds block");

    assert!(matches!(err, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    assert_eq!(fs::read_to_string(&path).expect("read manifest"), original);
}

#[test]
fn a_multiline_flow_sequence_is_refused_rather_than_rewritten() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let original = "minimumReleaseAgeExclude: [\n  foo@1.0.0, # pinned\n  bar@2.0.0,\n]\n";
    fs::write(&path, original).expect("seed manifest");

    let err = crate::set_minimum_release_age_excludes(dir.path(), &["baz@3.0.0".to_string()])
        .expect_err("must refuse a multi-line inline sequence");

    assert!(matches!(err, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    assert_eq!(fs::read_to_string(&path).expect("read manifest"), original);
}

#[test]
fn a_multiline_flow_block_is_dropped_whole_when_it_empties() {
    let original = "packages:\n  - '*'\noverrides: {\n  foo: link:../foo, # pinned\n}\n";
    let out = run_remove_overrides(Some(original), &["foo"]).expect("file kept");
    assert_eq!(out, "packages:\n  - '*'\n");
}

#[test]
fn a_multiline_flow_block_is_deleted_whole_by_config_delete() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&path, "overrides: {\n  foo: 1.0.0, # pinned\n}\npackages:\n  - '*'\n")
        .expect("seed manifest");

    crate::update_manifest_field(&path, "overrides", &serde_json::Value::Null)
        .expect("update_manifest_field succeeds");

    assert_eq!(fs::read_to_string(&path).expect("read manifest"), "packages:\n  - '*'\n");
}

/// A block whose value has the wrong shape for its setting never reaches
/// the writers: the typed parse rejects the manifest first.
#[test]
fn a_flow_collection_of_the_wrong_kind_fails_to_parse() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let original = "allowBuilds: [ foo ]\n";
    fs::write(&path, original).expect("seed manifest");

    let err = crate::set_allow_builds(dir.path(), [("bar", true)])
        .expect_err("must refuse a sequence where allowBuilds expects a mapping");

    assert!(matches!(err, crate::UpdateWorkspaceManifestError::Parse { .. }));
    assert_eq!(fs::read_to_string(&path).expect("read manifest"), original);
}

#[test]
fn a_whole_document_flow_mapping_is_refused_rather_than_corrupted() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    // The keys of a document written as one flow mapping are not
    // top-level lines, so no splice (nor a new top-level block) can
    // address them.
    let original = "{ overrides: { foo: 1.0.0 } }\n";
    fs::write(&path, original).expect("seed manifest");

    let err = crate::set_overrides(dir.path(), [("bar", "2.0.0")])
        .expect_err("must refuse a whole-document flow mapping");

    assert!(matches!(err, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    assert_eq!(fs::read_to_string(&path).expect("read manifest"), original);
}

#[test]
fn an_aliased_block_is_refused_rather_than_corrupted() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let original = "catalog: &pins { foo: ^1.0.0 }\ncatalogs: { other: *pins }\n";
    fs::write(&path, original).expect("seed manifest");

    let err = update_workspace_manifest(
        dir.path(),
        &UpdateWorkspaceManifestOptions {
            updated_catalogs: Some(&catalogs(&[("other", &[("bar", "^2.0.0")])])),
            ..Default::default()
        },
    )
    .expect_err("must refuse an aliased catalog block");

    assert!(matches!(err, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    assert_eq!(fs::read_to_string(&path).expect("read manifest"), original);
}

#[test]
fn a_field_holding_a_line_separator_stays_editable() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&path, "packages:\n  - '*'\n").expect("seed manifest");
    let overrides = serde_json::json!({ "foo": "link:../foo\u{2028}bar" });

    crate::update_manifest_field(&path, "overrides", &overrides)
        .expect("update_manifest_field succeeds");
    crate::set_overrides(dir.path(), [("baz", "2.0.0")]).expect("set_overrides succeeds");

    let text = fs::read_to_string(&path).expect("read manifest");
    let parsed: serde_json::Map<String, serde_json::Value> =
        serde_saphyr::from_str(&text).unwrap_or_else(|error| panic!("{error}:\n{text}"));
    assert_eq!(
        parsed["overrides"],
        serde_json::json!({ "baz": "2.0.0", "foo": "link:../foo\u{2028}bar" }),
        "manifest:\n{text}",
    );
}

#[test]
fn multiline_age_policy_is_refused_only_when_an_exclusion_needs_pruning() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let source = "agePolicy: {min: 7d,\n  exclude: [example], unused: prune}\n";
    fs::write(&path, source).unwrap();
    let mut resolved = crate::ResolvedPackageVersions::default();
    let prune = |versions: &crate::ResolvedPackageVersions| {
        update_workspace_manifest(
            dir.path(),
            &UpdateWorkspaceManifestOptions {
                prune_minimum_release_age_excludes: Some(versions),
                ..Default::default()
            },
        )
    };
    let error = prune(&resolved).unwrap_err();
    assert!(matches!(error, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    resolved.insert("example".to_string(), ["1.0.0".to_string()].into());
    prune(&resolved).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[test]
fn prune_trust_policy_in_a_multiline_flow_mapping() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let source = "trustPolicy: {mode: no-downgrade,\n  exclude: [example], unused: prune}\n";
    fs::write(&path, source).unwrap();
    update_workspace_manifest(
        dir.path(),
        &UpdateWorkspaceManifestOptions {
            prune_trust_policy_excludes: Some(&crate::ResolvedPackageVersions::default()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), source.replace("[example]", "[]"));
}

#[test]
fn multiline_age_policy_allows_repeated_approvals_but_refuses_replacements() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let source = "agePolicy: {min: 7d,\n  exclude: [example@1.0.0]}\n";
    fs::write(&path, source).unwrap();
    let opts = UpdateWorkspaceManifestOptions {
        added_minimum_release_age_excludes: &["example@1.0.0".to_string()],
        ..Default::default()
    };
    update_workspace_manifest(dir.path(), &opts).unwrap();
    let error =
        crate::set_minimum_release_age_excludes(dir.path(), &["other".to_string()]).unwrap_err();
    assert!(matches!(error, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[test]
fn repeated_approval_cannot_hide_a_failed_partial_prune_of_a_flat_list() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let source = "minimumReleaseAgeExclude: [\n  example@1.0.0,\n  stale@1.0.0,\n]\n";
    fs::write(&path, source).unwrap();
    let mut resolved = crate::ResolvedPackageVersions::default();
    resolved.insert("example".to_string(), ["1.0.0".to_string()].into());
    let opts = UpdateWorkspaceManifestOptions {
        added_minimum_release_age_excludes: &["example@1.0.0".to_string()],
        prune_minimum_release_age_excludes: Some(&resolved),
        ..Default::default()
    };
    let error = update_workspace_manifest(dir.path(), &opts).unwrap_err();
    assert!(matches!(error, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[test]
fn partially_pruning_a_multiline_flat_trust_list_keeps_the_mapping() {
    for entries in ["keep,\n  gone", "gone # unused\n  , keep # needed"] {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
        let source = format!("trustPolicy: {{unused: prune}}\ntrustPolicyExclude: [{entries}\n]\n");
        fs::write(&path, source).unwrap();
        let mut resolved = crate::ResolvedPackageVersions::default();
        resolved.insert("keep".to_string(), ["1.0.0".to_string()].into());
        update_workspace_manifest(
            dir.path(),
            &UpdateWorkspaceManifestOptions {
                prune_trust_policy_excludes: Some(&resolved),
                ..Default::default()
            },
        )
        .unwrap();
        let updated = fs::read_to_string(path).unwrap();
        let parsed = pnpm_yaml_document_sync::parse(&updated).unwrap();
        assert_eq!(parsed["trustPolicyExclude"], serde_json::json!(["keep"]));
        assert_eq!(parsed["trustPolicy"]["unused"], "prune");
    }
}

#[test]
fn prune_trust_policy_preserves_comments_on_surviving_flow_items() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let source = "trustPolicy:\n  unused: prune\n  exclude: [\n    # obsolete exception\n    gone # remove\n    # keep this one\n    , 'keep*', # future versions\n    'pkg@1.0.0 || 2.0.0', # needed\n    # remove this comment too\n    outdated, 'other*', # same line\n    obsolete # drop\n  ]\n";
    fs::write(&path, source).unwrap();
    let mut resolved = crate::ResolvedPackageVersions::default();
    resolved.insert("pkg".to_owned(), ["1.0.0".to_owned()].into());
    update_workspace_manifest(
        dir.path(),
        &UpdateWorkspaceManifestOptions {
            prune_trust_policy_excludes: Some(&resolved),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "trustPolicy:\n  unused: prune\n  exclude: [\n    # keep this one\n    'keep*', # future versions\n    \"pkg@1.0.0\", # needed\n    'other*', # same line\n  ]\n",
    );
}

#[test]
fn prune_trust_policy_removes_the_tags_of_edited_flow_items() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let source = "trustPolicy:\n  unused: prune\n  exclude: [\n    !!str gone, # remove\n    !!str 'pkg@1.0.0 || 2.0.0', # needed\n    !!str 'keep*', # future versions\n  ]\n";
    fs::write(&path, source).unwrap();
    let mut resolved = crate::ResolvedPackageVersions::default();
    resolved.insert("pkg".to_owned(), ["1.0.0".to_owned()].into());
    update_workspace_manifest(
        dir.path(),
        &UpdateWorkspaceManifestOptions {
            prune_trust_policy_excludes: Some(&resolved),
            ..Default::default()
        },
    )
    .unwrap();
    let updated = fs::read_to_string(path).unwrap();
    eprintln!("UPDATED:\n{updated}\n");
    assert_eq!(
        updated,
        "trustPolicy:\n  unused: prune\n  exclude: [\n    \"pkg@1.0.0\", # needed\n    !!str 'keep*', # future versions\n  ]\n",
    );
}

#[test]
fn prune_trust_policy_keeps_the_last_name_beside_a_negated_flow_item() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    let source = "trustPolicy:\n  unused: prune\n  exclude: [\n    unused, # keep\n    gone@1.0.0, # remove\n    '!risky', # keep too\n  ]\n";
    fs::write(&path, source).unwrap();
    update_workspace_manifest(
        dir.path(),
        &UpdateWorkspaceManifestOptions {
            prune_trust_policy_excludes: Some(&crate::ResolvedPackageVersions::default()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "trustPolicy:\n  unused: prune\n  exclude: [\n    unused, # keep\n    '!risky', # keep too\n  ]\n",
    );
}

#[test]
fn prune_trust_policy_detaches_shared_flow_exclusions() {
    let exclusions =
        "&exceptions [\n    gone, # unused by trust policy\n    'keep*', # retained\n  ]";
    for source in [
        format!(
            "trustPolicyExclude: {exclusions}\ntrustPolicy:\n  unused: prune\n  exclude: *exceptions\n",
        ),
        format!(
            "agePolicy:\n  exclude: {exclusions}\ntrustPolicy:\n  unused: prune\n  exclude: *exceptions\n",
        ),
        format!(
            "trustPolicy:\n  unused: prune\n  exclude: {exclusions}\nagePolicy:\n  exclude: *exceptions\n",
        ),
    ] {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
        fs::write(&path, source).unwrap();
        update_workspace_manifest(
            dir.path(),
            &UpdateWorkspaceManifestOptions {
                prune_trust_policy_excludes: Some(&crate::ResolvedPackageVersions::default()),
                ..Default::default()
            },
        )
        .unwrap();
        let updated = fs::read_to_string(path).unwrap();
        assert!(updated.contains("'keep*', # retained"), "{updated}");
        let parsed = pnpm_yaml_document_sync::parse(&updated).unwrap();
        assert_eq!(parsed["trustPolicy"]["exclude"], serde_json::json!(["keep*"]));
        let shared = parsed
            .get("trustPolicyExclude")
            .unwrap_or_else(|| &parsed["agePolicy"]["exclude"]);
        assert_eq!(shared, &serde_json::json!(["gone", "keep*"]));
    }
}
