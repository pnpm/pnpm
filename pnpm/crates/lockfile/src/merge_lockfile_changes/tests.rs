use crate::{
    Lockfile,
    PackageKey,
    PkgName,
    merge_lockfile_changes,
};
use std::path::Path;

fn parse(yaml: &str) -> Lockfile {
    Lockfile::parse(yaml, Path::new("pnpm-lock.yaml")).unwrap().unwrap()
}

fn merged(ours: &str, theirs: &str) -> Lockfile {
    merge_lockfile_changes(&parse(ours), &parse(theirs))
}

const OURS: &str = "\
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      is-positive:
        specifier: ^3.0.0
        version: 3.0.0
      only-ours:
        specifier: ^1.0.0
        version: 1.0.0
packages:
  is-positive@3.0.0:
    resolution: {integrity: sha512-ours}
  only-ours@1.0.0:
    resolution: {integrity: sha512-only-ours}
snapshots:
  is-positive@3.0.0: {}
  only-ours@1.0.0: {}
";

const THEIRS: &str = "\
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      is-positive:
        specifier: ^3.1.0
        version: 3.1.0
  packages/theirs:
    devDependencies:
      only-theirs:
        specifier: ^2.0.0
        version: 2.0.0
packages:
  is-positive@3.1.0:
    resolution: {integrity: sha512-theirs}
  only-theirs@2.0.0:
    resolution: {integrity: sha512-only-theirs}
snapshots:
  is-positive@3.1.0: {}
  only-theirs@2.0.0: {}
";

#[test]
fn the_higher_version_wins_and_the_specifier_follows_the_change() {
    let merged = merged(OURS, THEIRS);
    let root = merged.importers.get(".").expect("the root importer survives the merge");
    let dependencies = root.dependencies.as_ref().expect("the root has dependencies");
    let is_positive = &dependencies[&PkgName::parse("is-positive").unwrap()];
    assert_eq!(is_positive.version.to_string(), "3.1.0");
    assert_eq!(is_positive.specifier, "^3.1.0");
}

/// pnpm's `mergeVersions` keeps ours only when it is strictly greater, so
/// the incoming lockfile cannot silently downgrade a dependency.
#[test]
fn a_lower_incoming_version_loses() {
    let merged = merged(THEIRS, OURS);
    let dependencies = merged.importers["."].dependencies.as_ref().unwrap();
    let is_positive = &dependencies[&PkgName::parse("is-positive").unwrap()];
    assert_eq!(is_positive.version.to_string(), "3.1.0");
}

#[test]
fn entries_only_one_side_records_all_survive() {
    let merged = merged(OURS, THEIRS);
    let dependencies = merged.importers["."].dependencies.as_ref().unwrap();
    assert!(dependencies.contains_key(&PkgName::parse("only-ours").unwrap()));
    assert!(merged.importers.contains_key("packages/theirs"));

    let packages = merged.packages.as_ref().unwrap();
    let mut names: Vec<String> = packages
        .keys()
        .map(ToString::to_string)
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["is-positive@3.0.0", "is-positive@3.1.0", "only-ours@1.0.0", "only-theirs@2.0.0"],
    );
    assert_eq!(merged.snapshots.as_ref().unwrap().len(), 4);
}

/// An entry both sides record merges field by field, the way pnpm's
/// object spread does, a field only ours carries is not dropped because
/// theirs omits it.
#[test]
fn a_shared_entry_keeps_the_fields_only_one_side_records() {
    let ours = "\
lockfileVersion: '9.0'
packages:
  is-positive@3.0.0:
    resolution: {integrity: sha512-old}
    hasBin: true
snapshots:
  is-positive@3.0.0:
    optional: true
";
    let theirs = "\
lockfileVersion: '9.0'
packages:
  is-positive@3.0.0:
    resolution: {integrity: sha512-new}
    deprecated: do not use
snapshots:
  is-positive@3.0.0:
    transitivePeerDependencies:
      - react
";
    let merged = merged(ours, theirs);
    let key: PackageKey = "is-positive@3.0.0".parse().unwrap();
    let entry = &merged.packages.as_ref().unwrap()[&key];
    assert_eq!(entry.has_bin, Some(true), "ours survives what theirs omits");
    assert_eq!(entry.deprecated.as_deref(), Some("do not use"));

    let snapshot = &merged.snapshots.as_ref().unwrap()[&key];
    assert!(snapshot.optional, "ours survives what theirs omits");
    assert_eq!(
        snapshot.transitive_peer_dependencies.as_deref(),
        Some(["react".to_string()].as_slice()),
    );
}

/// The merged lockfile is what the install then resolves against, so the
/// recorded-config fields are deliberately dropped rather than picked
/// from one side, the install writes its own back.
#[test]
fn the_recorded_configuration_is_preserved_and_merged() {
    let ours = "\
lockfileVersion: '9.0'
settings:
  autoInstallPeers: true
  excludeLinksFromLockfile: false
  dedupePeers: true
overrides:
  foo: 1.0.0
  bar: 2.0.0
neverBuiltDependencies:
  - fsevents
onlyBuiltDependencies:
  - esbuild
packageExtensionsChecksum: checksum-ours
pnpmfileChecksum: checksum-pnpmfile-ours
ignoredOptionalDependencies:
  - fsevents
patchedDependencies:
  foo@1.0.0: hash-ours
  baz@3.0.0: hash-baz
catalogs:
  default:
    react:
      specifier: ^18.0.0
      version: 18.2.0
    lodash:
      specifier: ^4.17.20
      version: 4.17.21
time:
  foo: '2024-01-01T00:00:00.000Z'
";
    let theirs = "\
lockfileVersion: '9.0'
settings:
  autoInstallPeers: false
  excludeLinksFromLockfile: true
  peersSuffixMaxLength: 500
overrides:
  foo: 1.1.0
  qar: 3.0.0
neverBuiltDependencies:
  - node-gyp
onlyBuiltDependencies:
  - sqlite3
packageExtensionsChecksum: checksum-theirs
pnpmfileChecksum: checksum-pnpmfile-theirs
ignoredOptionalDependencies:
  - node-gyp
patchedDependencies:
  foo@1.0.0: hash-theirs
  qar@2.0.0: hash-qar
catalogs:
  default:
    react:
      specifier: ^18.3.0
      version: 18.3.1
    axios:
      specifier: ^1.0.0
      version: 1.6.0
  other:
    vue:
      specifier: ^3.0.0
      version: 3.4.0
time:
  bar: '2024-02-01T00:00:00.000Z'
";
    let merged = merged(ours, theirs);
    let settings = merged.settings.expect("settings preserved");
    assert!(settings.auto_install_peers);
    assert!(settings.exclude_links_from_lockfile);
    assert_eq!(settings.dedupe_peers, Some(true));
    assert_eq!(settings.peers_suffix_max_length, Some(500));

    let overrides = merged.overrides.expect("overrides preserved");
    assert_eq!(overrides.get("foo").map(String::as_str), Some("1.1.0"));
    assert_eq!(overrides.get("bar").map(String::as_str), Some("2.0.0"));
    assert_eq!(overrides.get("qar").map(String::as_str), Some("3.0.0"));

    assert_eq!(
        merged.extra.get("neverBuiltDependencies"),
        Some(&serde_json::json!(["fsevents", "node-gyp"])),
    );
    assert_eq!(
        merged.extra.get("onlyBuiltDependencies"),
        Some(&serde_json::json!(["esbuild", "sqlite3"])),
    );

    assert_eq!(merged.package_extensions_checksum.as_deref(), Some("checksum-ours"));
    assert_eq!(merged.pnpmfile_checksum.as_deref(), Some("checksum-pnpmfile-ours"));
    assert_eq!(
        merged.ignored_optional_dependencies.as_deref(),
        Some(["fsevents".to_string(), "node-gyp".to_string()].as_slice()),
    );

    let patched = merged.patched_dependencies.expect("patched_dependencies preserved");
    assert_eq!(patched.get("foo@1.0.0").map(String::as_str), Some("hash-theirs"));
    assert_eq!(patched.get("baz@3.0.0").map(String::as_str), Some("hash-baz"));
    assert_eq!(patched.get("qar@2.0.0").map(String::as_str), Some("hash-qar"));

    let catalogs = merged.catalogs.expect("catalogs preserved");
    let default_cat = &catalogs["default"];
    assert_eq!(default_cat["react"].specifier, "^18.3.0");
    assert_eq!(default_cat["react"].version, "18.3.1");
    assert_eq!(default_cat["lodash"].specifier, "^4.17.20");
    assert_eq!(default_cat["lodash"].version, "4.17.21");
    assert_eq!(default_cat["axios"].specifier, "^1.0.0");
    assert_eq!(default_cat["axios"].version, "1.6.0");

    let other_cat = &catalogs["other"];
    assert_eq!(other_cat["vue"].specifier, "^3.0.0");
    assert_eq!(other_cat["vue"].version, "3.4.0");

    let time = merged.time.expect("time preserved");
    assert_eq!(time.get("foo").map(String::as_str), Some("2024-01-01T00:00:00.000Z"));
    assert_eq!(time.get("bar").map(String::as_str), Some("2024-02-01T00:00:00.000Z"));
}

#[test]
fn merging_preserves_matching_untracked_hook_state() {
    let merged = merged(
        "lockfileVersion: '9.0'\nuntrackedPnpmfileReadPackageHook: false\n",
        "lockfileVersion: '9.0'\nuntrackedPnpmfileReadPackageHook: false\n",
    );
    assert_eq!(merged.untracked_pnpmfile_read_package_hook(), Some(false));
}

#[test]
fn merging_marks_conflicting_untracked_hook_state_for_resolution() {
    let merged = merged(
        "lockfileVersion: '9.0'\nuntrackedPnpmfileReadPackageHook: false\n",
        "lockfileVersion: '9.0'\nuntrackedPnpmfileReadPackageHook: true\n",
    );
    assert_eq!(merged.untracked_pnpmfile_read_package_hook(), Some(true));
}

/// A tool driving pnpm records its own state in a top-level block beside
/// pnpm's; merging two branches' lockfiles must not delete it. Ours wins a
/// conflict, matching the precedence the other fields use.
#[test]
fn merging_unions_the_foreign_top_level_keys() {
    let mut ours = parse("lockfileVersion: '9.0'\n");
    ours.extra.insert("bit".to_string(), serde_json::json!({ "depsRequiringBuild": ["ours"] }));
    let mut theirs = parse("lockfileVersion: '9.0'\n");
    theirs.extra.insert("bit".to_string(), serde_json::json!({ "depsRequiringBuild": ["theirs"] }));
    theirs.extra.insert("other-tool".to_string(), serde_json::json!(true));

    let merged = merge_lockfile_changes(&ours, &theirs);

    assert_eq!(merged.extra["bit"], serde_json::json!({ "depsRequiringBuild": ["ours"] }));
    assert_eq!(merged.extra["other-tool"], serde_json::json!(true));
}

#[test]
fn a_merged_lockfile_records_no_resolution_settings() {
    let recorded = OURS.replacen(
        "importers:",
        "settings:\n  autoInstallPeers: true\n  excludeLinksFromLockfile: false\n  autoDedupe: true\nimporters:",
        1,
    );
    for (ours, theirs) in [(recorded.as_str(), recorded.as_str()), (recorded.as_str(), THEIRS)] {
        let settings = merged(ours, theirs).settings.unwrap();
        assert_eq!(settings.resolution, crate::ResolutionSettings::default());
    }
}

#[test]
fn merged_resolution_settings_stay_only_when_all_graph_settings_agree() {
    let base = OURS.replacen(
        "importers:",
        "settings:\n  autoInstallPeers: true\n  excludeLinksFromLockfile: false\n  autoDedupe: false\n  dedupePeerDependents: true\nimporters:",
        1,
    );
    let same = THEIRS.replacen(
        "importers:",
        "settings:\n  autoInstallPeers: true\n  excludeLinksFromLockfile: false\n  autoDedupe: false\n  dedupePeerDependents: true\nimporters:",
        1,
    );
    let matching = merged(&base, &same).settings.unwrap();
    assert_eq!(matching.resolution.auto_dedupe, Some(false));
    assert_eq!(matching.resolution.dedupe_peer_dependents, Some(true));

    let different_peer_policy =
        base.replacen("autoInstallPeers: true", "autoInstallPeers: false", 1);
    let mismatched = merged(&base, &different_peer_policy).settings.unwrap();
    assert_eq!(mismatched.resolution, crate::ResolutionSettings::default());
}

#[test]
fn merged_platform_coverage_requires_resolution_only_when_the_sides_differ() {
    let linux = OURS.replacen("importers:", "settings:\n  autoInstallPeers: true\n  excludeLinksFromLockfile: false\n  resolvePlatforms: [linux-x64]\nimporters:", 1);
    let mac = linux.replace("[linux-x64]", "[darwin-arm64]");
    for other in [&mac, THEIRS] {
        assert_eq!(merged(&linux, other).settings.unwrap().resolve_platforms, Some(vec![]));
    }
    assert_eq!(
        merged(&linux, &linux).settings.unwrap().resolve_platforms,
        Some(vec!["linux-x64".into()]),
    );
}

/// No entry hashes to an empty string, so the next install resolves the
/// tools of such a repository again.
#[test]
fn merged_release_tool_hashes_are_empty_where_the_sides_differ() {
    let recorded = |tools: &str| {
        let settings = format!(
            "settings:\n  autoInstallPeers: true\n  excludeLinksFromLockfile: false\n  ghReleaseTools: {tools}\nimporters:",
        );
        OURS.replacen("importers:", &settings, 1)
    };
    let ours = recorded("{acme/kit: sha256-one, acme/other: sha256-same}");
    let theirs = recorded("{acme/kit: sha256-two, acme/other: sha256-same}");
    let hashes = |kit: &str| {
        let hashes = [("acme/kit", kit), ("acme/other", "sha256-same")];
        Some(
            hashes
                .map(|(repository, hash)| (repository.to_string(), hash.to_string()))
                .into(),
        )
    };
    assert_eq!(merged(&ours, &theirs).settings.unwrap().gh_release_tools, hashes(""));
    assert_eq!(merged(&ours, &ours).settings.unwrap().gh_release_tools, hashes("sha256-one"));
    let one_sided = [("acme/kit", ""), ("acme/other", "")];
    let one_sided = one_sided.map(|(repository, hash)| (repository.to_string(), hash.to_string()));
    for (ours, theirs) in [(ours.as_str(), THEIRS), (THEIRS, ours.as_str())] {
        let settings = merged(ours, theirs).settings.unwrap();
        assert_eq!(settings.gh_release_tools, Some(one_sided.clone().into()));
    }
}

#[test]
fn merged_env_platform_coverage_requires_resolution_only_when_the_sides_differ() {
    let with_platforms = |platforms: Option<&[&str]>| {
        let mut env = crate::EnvLockfile::create();
        env.set_resolve_platforms(platforms.map(|platforms| {
            platforms
                .iter()
                .map(ToString::to_string)
                .collect()
        }));
        env
    };
    let linux = with_platforms(Some(&["linux-x64"]));
    for other in [with_platforms(Some(&["darwin-arm64"])), with_platforms(None)] {
        let merged = crate::merge_env_lockfile_changes(&linux, &other);
        assert_eq!(merged.resolve_platforms(), Some([].as_slice()));
    }
    let merged = crate::merge_env_lockfile_changes(&linux, &linux);
    assert_eq!(merged.resolve_platforms(), Some(["linux-x64".to_string()].as_slice()));
}

/// Entries pinning another hash cannot share a lockfile with ours, so the
/// resolution after the merge resolves them again.
#[test]
fn a_side_pinning_another_integrity_target_lends_no_entries() {
    let theirs = THEIRS.replacen(
        "lockfileVersion: '9.0'\n",
        "lockfileVersion: '9.0'\nsettings:\n  autoInstallPeers: true\n  excludeLinksFromLockfile: false\n  integrityTarget: tar\n",
        1,
    );
    let merged = merged(OURS, &theirs);
    assert_eq!(merged.integrity_target(), crate::IntegrityTarget::Resource);
    let packages = merged.packages.as_ref().unwrap();
    assert!(packages.contains_key(&"is-positive@3.0.0".parse::<PackageKey>().unwrap()));
    assert!(!packages.contains_key(&"only-theirs@2.0.0".parse::<PackageKey>().unwrap()));
    let snapshots = merged.snapshots.as_ref().unwrap();
    assert!(!snapshots.contains_key(&"only-theirs@2.0.0".parse::<PackageKey>().unwrap()));
}

#[test]
fn merging_preserves_and_merges_importer_metadata() {
    let ours = "\
lockfileVersion: '9.0'
importers:
  .:
    publishDirectory: dist
    linkDirectory: false
    dependenciesMeta:
      only-ours:
        injected: true
      shared:
        injected: true
        patch: patches/old.patch
  packages/ours-only:
    publishDirectory: build
    linkDirectory: false
    dependenciesMeta:
      ours-dep:
        injected: true
";
    let theirs = "\
lockfileVersion: '9.0'
importers:
  .:
    publishDirectory: out
    dependenciesMeta:
      only-theirs:
        injected: true
      shared:
        patch: patches/new.patch
  packages/theirs-only:
    publishDirectory: lib
    linkDirectory: false
    dependenciesMeta:
      theirs-dep:
        injected: true
  packages/empty-meta:
    dependenciesMeta: {}
";
    let merged = merged(ours, theirs);

    let root = &merged.importers["."];
    assert_eq!(root.publish_directory.as_deref(), Some("out"));
    assert_eq!(root.link_directory, Some(false));
    assert_eq!(
        root.dependencies_meta,
        Some(serde_json::json!({
            "only-ours": { "injected": true },
            "only-theirs": { "injected": true },
            "shared": { "injected": true, "patch": "patches/new.patch" },
        })),
    );

    let ours_only = &merged.importers["packages/ours-only"];
    assert_eq!(ours_only.publish_directory.as_deref(), Some("build"));
    assert_eq!(ours_only.link_directory, Some(false));
    assert_eq!(
        ours_only.dependencies_meta,
        Some(serde_json::json!({ "ours-dep": { "injected": true } })),
    );

    let theirs_only = &merged.importers["packages/theirs-only"];
    assert_eq!(theirs_only.publish_directory.as_deref(), Some("lib"));
    assert_eq!(theirs_only.link_directory, Some(false));
    assert_eq!(
        theirs_only.dependencies_meta,
        Some(serde_json::json!({ "theirs-dep": { "injected": true } })),
    );

    assert_eq!(merged.importers["packages/empty-meta"].dependencies_meta, None);
}

#[test]
fn merging_normalizes_link_directory_true_and_orphan_link_directory() {
    let ours = "\
lockfileVersion: '9.0'
importers:
  packages/true-wins:
    publishDirectory: dist
    linkDirectory: false
  packages/true-ours:
    publishDirectory: dist
    linkDirectory: true
  packages/orphan-link:
    linkDirectory: false
  packages/scalar-meta:
    dependenciesMeta:
      dep: 'ours'
";
    let theirs = "\
lockfileVersion: '9.0'
importers:
  packages/true-wins:
    publishDirectory: dist
    linkDirectory: true
  packages/true-ours:
    publishDirectory: dist
  packages/orphan-link: {}
  packages/scalar-meta:
    dependenciesMeta:
      dep: 'theirs'
";
    let merged = merged(ours, theirs);
    assert_eq!(merged.importers["packages/true-wins"].link_directory, None);
    assert_eq!(merged.importers["packages/true-ours"].link_directory, None);
    assert_eq!(merged.importers["packages/orphan-link"].link_directory, None);
    assert_eq!(
        merged.importers["packages/scalar-meta"].dependencies_meta,
        Some(serde_json::json!({ "dep": "theirs" })),
    );
}

#[test]
fn merging_preserves_in_memory_importer_specifiers() {
    let mut ours = parse(OURS);
    ours.importers.get_mut(".").unwrap().specifiers = Some(std::collections::HashMap::from([
        ("is-positive".to_string(), "^3.0.0".to_string()),
        ("only-ours".to_string(), "^1.0.0".to_string()),
    ]));
    let mut theirs = parse(THEIRS);
    theirs.importers.get_mut(".").unwrap().specifiers =
        Some(std::collections::HashMap::from([("is-positive".to_string(), "^3.1.0".to_string())]));

    let merged = merge_lockfile_changes(&ours, &theirs);
    let specifiers =
        merged.importers["."].specifiers.as_ref().expect("in-memory specifiers survive");
    assert_eq!(specifiers.get("is-positive").map(String::as_str), Some("^3.1.0"));
    assert_eq!(specifiers.get("only-ours").map(String::as_str), Some("^1.0.0"));
}

#[test]
fn merging_packages_and_snapshots_preserves_overlap_disjoint_and_precedence() {
    let peers = [pnpm_deps_path::PeerId::DepPath("dep-a@1.0.0".into())];
    let peer_suffix = crate::PeerBindings::suffix_of(&peers, 3);
    let shared_same_key: PackageKey = format!("shared-same@1.0.0{peer_suffix}").parse().unwrap();
    let mut ours = parse(&format!(
        "\
lockfileVersion: '9.0'
packages:
  shared-same@1.0.0:
    resolution: {{integrity: sha512-same}}
    hasBin: true
  shared-conflict@1.0.0:
    resolution: {{integrity: sha512-ours}}
    hasBin: true
  only-ours@1.0.0:
    resolution: {{integrity: sha512-only-ours}}
snapshots:
  'shared-same@1.0.0{peer_suffix}':
    dependencies:
      dep-a: 1.0.0
  shared-conflict@1.0.0:
    optional: true
    dependencies:
      dep-a: 2.0.0
      dep-b: 1.0.0
      only-ours-dep: 1.0.0
    optionalDependencies:
      opt-a: 1.5.0
  only-ours@1.0.0: {{}}
",
    ));
    let shared_same_bindings = crate::RecordedPeerBindings::for_key(&shared_same_key, &peers);
    assert!(shared_same_bindings.is_some());
    ours.snapshots
        .as_mut()
        .unwrap()
        .get_mut(&shared_same_key)
        .unwrap()
        .recorded_peer_bindings = shared_same_bindings;

    let theirs = parse(&format!(
        "\
lockfileVersion: '9.0'
packages:
  shared-same@1.0.0:
    resolution: {{integrity: sha512-same}}
    hasBin: true
  shared-conflict@1.0.0:
    resolution: {{integrity: sha512-theirs}}
    deprecated: replaced
  only-theirs@2.0.0:
    resolution: {{integrity: sha512-only-theirs}}
snapshots:
  'shared-same@1.0.0{peer_suffix}':
    dependencies:
      dep-a: 1.0.0
  shared-conflict@1.0.0:
    transitivePeerDependencies:
      - react
    dependencies:
      dep-a: 1.0.0
      dep-b: 1.2.0
      only-theirs-dep: 1.0.0
    optionalDependencies:
      opt-a: 2.0.0
  only-theirs@2.0.0: {{}}
",
    ));

    let merged = merge_lockfile_changes(&ours, &theirs);
    let mut in_place = ours.clone();
    super::merge_lockfile_changes_into(&mut in_place, &theirs);
    assert_eq!(merged, in_place);

    let packages = merged.packages.as_ref().unwrap();
    assert_eq!(packages.len(), 4);
    assert!(packages.contains_key(&"only-ours@1.0.0".parse().unwrap()));
    assert!(packages.contains_key(&"only-theirs@2.0.0".parse().unwrap()));

    let conflict_pkg = &packages[&"shared-conflict@1.0.0".parse().unwrap()];
    assert_eq!(conflict_pkg.has_bin, Some(true));
    assert_eq!(conflict_pkg.deprecated.as_deref(), Some("replaced"));

    let snapshots = merged.snapshots.as_ref().unwrap();
    assert_eq!(snapshots.len(), 4);
    assert!(
        snapshots[&shared_same_key].recorded_peer_bindings.is_some(),
        "equal snapshot keeps recorded_peer_bindings without re-cloning",
    );

    let conflict_snap = &snapshots[&"shared-conflict@1.0.0".parse().unwrap()];
    assert!(conflict_snap.optional);
    assert_eq!(
        conflict_snap.transitive_peer_dependencies.as_deref(),
        Some(["react".to_string()].as_slice()),
    );
    let snap_deps = conflict_snap.dependencies.as_ref().unwrap();
    assert_eq!(snap_deps[&PkgName::parse("dep-a").unwrap()].to_string(), "2.0.0");
    assert_eq!(snap_deps[&PkgName::parse("dep-b").unwrap()].to_string(), "1.2.0");
    assert_eq!(snap_deps[&PkgName::parse("only-ours-dep").unwrap()].to_string(), "1.0.0");
    assert_eq!(snap_deps[&PkgName::parse("only-theirs-dep").unwrap()].to_string(), "1.0.0");
    let snap_opt = conflict_snap.optional_dependencies.as_ref().unwrap();
    assert_eq!(snap_opt[&PkgName::parse("opt-a").unwrap()].to_string(), "2.0.0");
}

#[test]
fn merging_optional_package_and_snapshot_maps_handles_absent_and_empty_sides() {
    let populated = parse(
        "\
lockfileVersion: '9.0'
packages:
  foo@1.0.0:
    resolution: {integrity: sha512-foo}
snapshots:
  foo@1.0.0: {}
",
    );
    let absent = parse("lockfileVersion: '9.0'\n");
    let mut empty = parse("lockfileVersion: '9.0'\n");
    empty.packages = Some(std::collections::HashMap::new());
    empty.snapshots = Some(std::collections::HashMap::new());

    let none_both = merge_lockfile_changes(&absent, &absent);
    assert!(none_both.packages.is_none());
    assert!(none_both.snapshots.is_none());

    let ours_none = merge_lockfile_changes(&absent, &populated);
    assert_eq!(
        ours_none.packages
            .as_ref()
            .unwrap()
            .len(),
        1,
    );
    assert_eq!(
        ours_none.snapshots
            .as_ref()
            .unwrap()
            .len(),
        1,
    );

    let theirs_none = merge_lockfile_changes(&populated, &absent);
    assert_eq!(
        theirs_none.packages
            .as_ref()
            .unwrap()
            .len(),
        1,
    );
    assert_eq!(
        theirs_none.snapshots
            .as_ref()
            .unwrap()
            .len(),
        1,
    );

    let ours_empty = merge_lockfile_changes(&empty, &populated);
    assert_eq!(
        ours_empty.packages
            .as_ref()
            .unwrap()
            .len(),
        1,
    );
    assert_eq!(
        ours_empty.snapshots
            .as_ref()
            .unwrap()
            .len(),
        1,
    );
}

#[test]
fn merging_legacy_built_dependency_arrays_preserves_order_duplicates_and_non_strings() {
    let mut ours = parse("lockfileVersion: '9.0'\n");
    ours.extra.insert(
        "neverBuiltDependencies".to_string(),
        serde_json::json!([
            "alpha",
            "beta",
            null,
            true,
            1,
            0.0,
            {"a": 1, "b": 2},
            [1, 2],
        ]),
    );
    ours.extra.insert("onlyBuiltDependencies".to_string(), serde_json::json!(["esbuild"]));

    let mut theirs = parse("lockfileVersion: '9.0'\n");
    theirs.extra.insert(
        "neverBuiltDependencies".to_string(),
        serde_json::json!([
            "beta",
            "gamma",
            "gamma",
            null,
            false,
            1.0,
            -0.0,
            {"b": 2, "a": 1},
            {"a": 1, "b": 3},
            [1, 2],
            [2, 1],
            "delta",
        ]),
    );
    theirs.extra.insert("onlyBuiltDependencies".to_string(), serde_json::json!("not-an-array"));

    let merged = merge_lockfile_changes(&ours, &theirs);
    assert_eq!(
        merged.extra["neverBuiltDependencies"],
        serde_json::json!([
            "alpha",
            "beta",
            null,
            true,
            1,
            0.0,
            {"a": 1, "b": 2},
            [1, 2],
            "gamma",
            false,
            1.0,
            {"a": 1, "b": 3},
            [2, 1],
            "delta",
        ]),
    );
    assert_eq!(merged.extra["onlyBuiltDependencies"], serde_json::json!(["esbuild"]));

    let large_ours: Vec<serde_json::Value> = (0..1200)
        .map(|index| serde_json::Value::String(format!("pkg-{index}")))
        .collect();
    let large_theirs: Vec<serde_json::Value> = (600..1500)
        .chain(1200..1250)
        .map(|index| serde_json::Value::String(format!("pkg-{index}")))
        .collect();
    let mut large_left = parse("lockfileVersion: '9.0'\n");
    large_left.extra.insert(
        "onlyBuiltDependencies".to_string(),
        serde_json::Value::Array(large_ours),
    );
    let mut large_right = parse("lockfileVersion: '9.0'\n");
    large_right.extra.insert(
        "onlyBuiltDependencies".to_string(),
        serde_json::Value::Array(large_theirs),
    );

    let large_merged = merge_lockfile_changes(&large_left, &large_right);
    let expected: Vec<serde_json::Value> = (0..1500)
        .map(|index| serde_json::Value::String(format!("pkg-{index}")))
        .collect();
    assert_eq!(large_merged.extra["onlyBuiltDependencies"], serde_json::Value::Array(expected));
}

#[test]
fn folding_multiple_branch_lockfiles_in_place_matches_pairwise_merge() {
    let base = parse(OURS);
    let branch_one = parse(THEIRS);
    let branch_two = parse(
        "\
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      is-positive:
        specifier: ^3.0.5
        version: 3.0.5
      extra-branch:
        specifier: ^4.0.0
        version: 4.0.0
packages:
  extra-branch@4.0.0:
    resolution: {integrity: sha512-extra}
snapshots:
  extra-branch@4.0.0: {}
",
    );

    let pairwise = merge_lockfile_changes(&merge_lockfile_changes(&base, &branch_one), &branch_two);
    let mut folded = base;
    super::merge_lockfile_changes_into(&mut folded, &branch_one);
    super::merge_lockfile_changes_into(&mut folded, &branch_two);
    assert_eq!(folded, pairwise);
}

#[test]
fn merging_env_lockfile_merges_overlapping_and_disjoint_entries() {
    let mut ours = crate::EnvLockfile::create();
    ours.importers.insert(
        ".".to_string(),
        crate::EnvImporterSnapshot {
            config_dependencies: std::collections::BTreeMap::from([(
                "shared-cfg".to_string(),
                crate::SpecifierAndResolution {
                    specifier: "^2.0.0".to_string(),
                    version: "2.0.0".to_string(),
                },
            )]),
            package_manager_dependencies: None,
        },
    );
    ours.packages.insert(
        "shared-cfg@2.0.0".parse().unwrap(),
        serde_json::from_value(serde_json::json!({
            "resolution": { "integrity": "sha512-cfg2" },
            "hasBin": true,
        }))
        .unwrap(),
    );
    ours.snapshots.insert("shared-cfg@2.0.0".parse().unwrap(), crate::SnapshotEntry::default());

    let mut theirs = crate::EnvLockfile::create();
    theirs.importers.insert(
        ".".to_string(),
        crate::EnvImporterSnapshot {
            config_dependencies: std::collections::BTreeMap::from([
                (
                    "shared-cfg".to_string(),
                    crate::SpecifierAndResolution {
                        specifier: "^1.0.0".to_string(),
                        version: "1.0.0".to_string(),
                    },
                ),
                (
                    "theirs-cfg".to_string(),
                    crate::SpecifierAndResolution {
                        specifier: "^1.2.0".to_string(),
                        version: "1.2.0".to_string(),
                    },
                ),
            ]),
            package_manager_dependencies: Some(std::collections::BTreeMap::from([(
                "node".to_string(),
                crate::SpecifierAndResolution {
                    specifier: "22.0.0".to_string(),
                    version: "22.0.0".to_string(),
                },
            )])),
        },
    );
    theirs.packages.insert(
        "shared-cfg@2.0.0".parse().unwrap(),
        serde_json::from_value(serde_json::json!({
            "resolution": { "integrity": "sha512-cfg2" },
            "deprecated": "old",
        }))
        .unwrap(),
    );
    theirs.packages.insert(
        "theirs-cfg@1.2.0".parse().unwrap(),
        serde_json::from_value(serde_json::json!({
            "resolution": { "integrity": "sha512-their-cfg" },
        }))
        .unwrap(),
    );
    theirs.snapshots.insert("theirs-cfg@1.2.0".parse().unwrap(), crate::SnapshotEntry::default());

    let merged = crate::merge_env_lockfile_changes(&ours, &theirs);
    let root = &merged.importers["."];
    assert_eq!(root.config_dependencies["shared-cfg"].version, "2.0.0");
    assert_eq!(root.config_dependencies["theirs-cfg"].version, "1.2.0");
    assert_eq!(root.package_manager_dependencies.as_ref().unwrap()["node"].version, "22.0.0");
    assert_eq!(merged.packages.len(), 2);
    assert_eq!(merged.packages[&"shared-cfg@2.0.0".parse().unwrap()].has_bin, Some(true));
    assert_eq!(
        merged.packages[&"shared-cfg@2.0.0".parse().unwrap()].deprecated.as_deref(),
        Some("old"),
    );
    assert_eq!(merged.snapshots.len(), 2);
}
