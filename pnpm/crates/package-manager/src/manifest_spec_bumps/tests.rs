use super::{
    ImporterDeclarations,
    ManifestSpecBumps,
    apply_manifest_spec_bumps,
    bumped_range,
    split_registry_alias,
};
use crate::VersionsOverrider;
use pnpm_catalogs_types::Catalogs;
use pnpm_config_parse_overrides::parse_overrides;
use pnpm_lockfile::{
    ImporterDepVersion,
    Lockfile,
    PkgName,
    ResolvedDependencyMap,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_registry::RangeSpecStyle;
use serde_json::json;
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    path::{
        Path,
        PathBuf,
    },
};

fn lockfile(source: &str) -> Lockfile {
    serde_saphyr::from_str(source).expect("parse lockfile")
}

fn specifier_of(group: Option<&ResolvedDependencyMap>, alias: &str) -> String {
    let alias = PkgName::parse(alias).expect("parse the alias");
    group.expect("the group is declared")[&alias].specifier.clone()
}

fn bumps(targets: &[(&str, DependencyGroup, &str)]) -> ManifestSpecBumps {
    let targets = targets
        .iter()
        .map(|(alias, group, declared)| ((*alias).to_string(), *group, (*declared).to_string()))
        .collect();
    ManifestSpecBumps {
        targets: BTreeMap::from([(".".to_string(), targets)]),
        range_spec_style: RangeSpecStyle::Major,
        applied: std::sync::Mutex::default(),
    }
}

fn apply_without_overrides(
    lockfile: &mut Lockfile,
    bumps: &ManifestSpecBumps,
    importer_manifests: &BTreeMap<String, &PackageManifest>,
) {
    let declarations = ImporterDeclarations { overrider: None, importer_manifests };
    apply_manifest_spec_bumps(lockfile, bumps, &declarations);
}

fn bump(declared: &str, version: &str) -> Option<String> {
    bump_under("dep", declared, version)
}

fn bump_under(alias: &str, declared: &str, version: &str) -> Option<String> {
    let version = version.parse::<ImporterDepVersion>().expect("parse the resolved version");
    bumped_range(alias, declared, &version, RangeSpecStyle::Major)
}

#[test]
fn keeps_the_declared_range_operator() {
    assert_eq!(bump("^1.0.0", "1.2.0").as_deref(), Some("^1.2.0"));
    assert_eq!(bump("~1.0.0", "1.0.3").as_deref(), Some("~1.0.3"));
    assert_eq!(bump("=1.0.0", "1.2.0").as_deref(), Some("=1.2.0"));
    assert_eq!(bump("1.0.0", "1.2.0").as_deref(), Some("1.2.0"));
}

#[test]
fn registry_ranges_still_bump_without_runtime_provisioning() {
    assert_eq!(bump("^1.0.0", "1.2.0").as_deref(), Some("^1.2.0"));
}

#[test]
fn a_declaration_that_pins_no_operator_keeps_its_shape_while_it_admits_the_version() {
    assert_eq!(bump(">=1.0.0", "3.1.0"), None);
    assert_eq!(bump("1 || 2", "1.2.0"), None);
    assert_eq!(bump(">=1.0.0 <2.0.0", "3.1.0").as_deref(), Some("^3.1.0"));
    assert_eq!(bump("*", "2.1.0").as_deref(), Some("^2.1.0"));
}

#[test]
fn a_declaration_that_already_names_the_version_is_left_alone() {
    assert_eq!(bump("^1.2.0", "1.2.0"), None);
    assert_eq!(bump("1.2.0", "1.2.0"), None);
}

#[test]
fn a_dist_tag_keeps_tracking_its_tag() {
    assert_eq!(bump("latest", "3.0.1"), None);
    assert_eq!(bump("next", "3.0.1"), None);
}

#[test]
fn a_prerelease_pick_keeps_the_declared_range_operator() {
    assert_eq!(bump("^1.0.0-beta.1", "1.0.0-beta.2").as_deref(), Some("^1.0.0-beta.2"));
    assert_eq!(bump("~1.0.0-beta.1", "1.0.0-beta.2").as_deref(), Some("~1.0.0-beta.2"));
    assert_eq!(bump("1.0.0-beta.1", "1.0.0-beta.2").as_deref(), Some("1.0.0-beta.2"));
    assert_eq!(bump("=1.0.0-beta.1", "1.0.0-beta.2").as_deref(), Some("=1.0.0-beta.2"));
}

#[test]
fn a_prerelease_pick_uses_an_exact_fallback_for_an_unsupported_range() {
    assert_eq!(bump(">=1.0.0-beta.1", "2.0.0-beta.1").as_deref(), Some("2.0.0-beta.1"));
    assert_eq!(bump("1 || 2", "2.1.0-beta.1").as_deref(), Some("2.1.0-beta.1"));
}

#[test]
fn an_npm_alias_keeps_pointing_at_the_same_package() {
    assert_eq!(
        bump("npm:is-positive@^3.0.0", "is-positive@3.1.0").as_deref(),
        Some("npm:is-positive@^3.1.0"),
    );
    assert_eq!(
        bump("npm:@scope/pkg@~1.0.0", "@scope/pkg@1.0.4").as_deref(),
        Some("npm:@scope/pkg@~1.0.4"),
    );
}

#[test]
fn a_jsr_range_moves_under_its_prefix() {
    assert_eq!(bump("jsr:^1.0.0", "@jsr/scope__pkg@1.2.0").as_deref(), Some("jsr:^1.2.0"));
    assert_eq!(
        bump("jsr:@scope/pkg@~1.0.0", "@jsr/scope__pkg@1.0.4").as_deref(),
        Some("jsr:@scope/pkg@~1.0.4"),
    );
}

/// A declaration naming only the package tracks the default tag, so there
/// is nothing to move.
#[test]
fn a_declaration_without_a_range_is_left_alone() {
    assert_eq!(bump("jsr:@scope/pkg", "@jsr/scope__pkg@1.2.0"), None);
    assert_eq!(bump("npm:is-positive", "is-positive@3.1.0"), None);
}

#[cfg_attr(not(feature = "runtime-provisioning"), ignore = "requires runtime provisioning")]
#[test]
fn a_node_runtime_range_moves_under_its_prefix() {
    let bump_node = |declared, version| bump_under("node", declared, version);
    assert_eq!(bump_node("runtime:^26.8.2", "runtime:26.9.0").as_deref(), Some("runtime:^26.9.0"));
    assert_eq!(bump_node("runtime:~26.8.2", "runtime:26.8.5").as_deref(), Some("runtime:~26.8.5"));
}

#[cfg_attr(not(feature = "runtime-provisioning"), ignore = "requires runtime provisioning")]
#[test]
fn a_node_runtime_update_keeps_compatible_compound_ranges() {
    for declaration in ["runtime:>= 20 <23", "runtime:^18 || ^22", "runtime:20 - 22"] {
        assert_eq!(bump_under("node", declaration, "runtime:22.11.0"), None);
    }
}

#[test]
fn a_node_runtime_declaration_that_already_names_the_version_is_left_alone() {
    assert_eq!(bump_under("node", "runtime:^26.9.0", "runtime:26.9.0"), None);
    assert_eq!(bump_under("node", "runtime:26.8.2", "runtime:26.8.2"), None);
}

#[cfg_attr(not(feature = "runtime-provisioning"), ignore = "requires runtime provisioning")]
#[test]
fn a_node_runtime_channel_is_dropped_unless_the_pick_is_a_prerelease() {
    let bump_node = |declared, version| bump_under("node", declared, version);
    assert_eq!(
        bump_node("runtime:rc/^26.8.2", "runtime:26.9.0").as_deref(),
        Some("runtime:^26.9.0"),
    );
    assert_eq!(
        bump_node("runtime:rc/^24.0.0-rc.3", "runtime:24.0.0-rc.4").as_deref(),
        Some("runtime:24.0.0-rc.4"),
    );
}

#[cfg_attr(not(feature = "runtime-provisioning"), ignore = "requires runtime provisioning")]
#[test]
fn a_node_runtime_tag_is_pinned_to_the_pick() {
    assert_eq!(
        bump_under("node", "runtime:latest", "runtime:26.9.0").as_deref(),
        Some("runtime:26.9.0"),
    );
}

#[test]
fn a_node_runtime_declaration_with_an_unknown_channel_is_left_alone() {
    assert_eq!(bump_under("node", "runtime:unknown/^26.8.2", "runtime:26.9.0"), None);
}

#[cfg_attr(not(feature = "runtime-provisioning"), ignore = "requires runtime provisioning")]
#[test]
fn a_deno_or_bun_runtime_declaration_moves_its_range_and_leaves_tags_alone() {
    for alias in ["deno", "bun"] {
        assert_eq!(
            bump_under(alias, "runtime:^1.2.0", "runtime:1.2.5").as_deref(),
            Some("runtime:^1.2.5"),
        );
        assert_eq!(
            bump_under(alias, "runtime:1.2.0", "runtime:1.2.5").as_deref(),
            Some("runtime:1.2.5"),
        );
        for declared in ["runtime:latest", "runtime:canary"] {
            assert_eq!(
                bump_under(alias, declared, "runtime:1.2.5"),
                None,
                "bump of {declared} under {alias}",
            );
        }
    }
}

#[test]
fn declarations_of_other_protocols_are_left_alone() {
    for declared in [
        "workspace:*",
        "workspace:^1.0.0",
        "link:../foo",
        "file:../foo.tgz",
        "catalog:default",
        "gh:^1.0.0",
        "https://example.com/foo.tgz",
    ] {
        assert_eq!(bump(declared, "1.2.0"), None, "{declared} should be left alone");
    }
}

#[test]
fn a_version_with_no_semver_to_pin_is_left_alone() {
    assert_eq!(bump("^1.0.0", "link:../foo"), None);
    assert_eq!(bump("^1.0.0", "file:../foo(react@18.0.0)"), None);
}

#[test]
fn a_peer_suffix_is_dropped_from_the_written_range() {
    assert_eq!(bump("^17.0.0", "17.0.2(react@17.0.2)").as_deref(), Some("^17.0.2"));
}

#[test]
fn registry_aliases_split_into_the_prefix_they_keep() {
    let split = |declared: &str| -> Option<(String, String)> {
        split_registry_alias(declared)
            .map(|(prefix, range)| (prefix.into_owned(), range.to_string()))
    };
    let some = |prefix: &str, range: &str| Some((prefix.to_string(), range.to_string()));
    assert_eq!(split("^1.0.0"), some("", "^1.0.0"));
    assert_eq!(split("npm:foo@^1.0.0"), some("npm:foo@", "^1.0.0"));
    assert_eq!(split("npm:foo@>=1.0.0 <2.0.0"), some("npm:foo@", ">=1.0.0 <2.0.0"));
    assert_eq!(split("npm:@scope/foo@^1.0.0"), some("npm:@scope/foo@", "^1.0.0"));
    assert_eq!(split("npm:^1.0.0"), some("npm:", "^1.0.0"));
    assert_eq!(split("npm:foo"), some("npm:foo@", ""));
    assert_eq!(split("jsr:^1.0.0"), some("jsr:", "^1.0.0"));
    assert_eq!(split("jsr:@scope/foo@^1.0.0"), some("jsr:@scope/foo@", "^1.0.0"));
    assert_eq!(split("jsr:@scope/foo@>=1.0.0 <2.0.0"), some("jsr:@scope/foo@", ">=1.0.0 <2.0.0"));
    assert_eq!(split("jsr:@scope/foo"), some("jsr:@scope/foo@", ""));
    assert_eq!(split("workspace:^1.0.0"), None);
    assert_eq!(split("gh:^1.0.0"), None);
}

/// `devEngines.runtime` reaches the update as a `runtime:` dependency under
/// `devDependencies`.
#[cfg_attr(not(feature = "runtime-provisioning"), ignore = "requires runtime provisioning")]
#[test]
fn a_runtime_bump_moves_the_lockfile_entry_and_reports_the_new_range() {
    let mut lockfile = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    devDependencies:
      node:
        specifier: runtime:^26.8.2
        version: runtime:26.9.0
",
    );

    let bumps = bumps(&[("node", DependencyGroup::Dev, "runtime:^26.8.2")]);
    apply_without_overrides(&mut lockfile, &bumps, &BTreeMap::new());

    let importer = &lockfile.importers["."];
    assert_eq!(specifier_of(importer.dev_dependencies.as_ref(), "node"), "runtime:^26.9.0");
    let applied = bumps.applied.into_inner().expect("never poisoned");
    let expected = (DependencyGroup::Dev, "runtime:^26.9.0".to_string());
    assert!(applied.manifests["."].contains(&("node".to_string(), expected.0, expected.1)));
}

/// A package declared in more than one direct group has one entry per group,
/// each with its own range. The bump has to read and rewrite the entry under
/// the group the declaration came from.
#[test]
fn a_bump_moves_the_entry_of_the_group_the_manifest_declared() {
    let mut lockfile = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.0.0
    devDependencies:
      foo:
        specifier: ^2.0.0
        version: 2.1.0
",
    );

    let bumps = bumps(&[("foo", DependencyGroup::Dev, "^2.0.0")]);
    apply_without_overrides(&mut lockfile, &bumps, &BTreeMap::new());

    let importer = &lockfile.importers["."];
    assert_eq!(specifier_of(importer.dev_dependencies.as_ref(), "foo"), "^2.1.0");
    assert_eq!(specifier_of(importer.dependencies.as_ref(), "foo"), "^1.0.0");
    let applied = bumps.applied.into_inner().expect("never poisoned");
    let expected = (DependencyGroup::Dev, "^2.1.0".to_string());
    assert!(applied.manifests["."].contains(&("foo".to_string(), expected.0, expected.1)));
}

#[test]
fn a_peer_bump_moves_the_materialized_lockfile_entry_and_reports_peer_group() {
    let mut lockfile = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.2.0
",
    );

    let bumps = bumps(&[("foo", DependencyGroup::Peer, "^1.0.0")]);
    apply_without_overrides(&mut lockfile, &bumps, &BTreeMap::new());

    let importer = &lockfile.importers["."];
    assert_eq!(specifier_of(importer.dependencies.as_ref(), "foo"), "^1.2.0");
    let applied = bumps.applied.into_inner().expect("never poisoned");
    let expected = (DependencyGroup::Peer, "^1.2.0".to_string());
    assert!(applied.manifests["."].contains(&("foo".to_string(), expected.0, expected.1)));
}

#[test]
fn shared_alias_bumps_are_reported_for_both_manifest_groups() {
    let mut lockfile = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.2.0
",
    );

    let bumps = bumps(&[
        ("foo", DependencyGroup::Prod, "^1.0.0"),
        ("foo", DependencyGroup::Peer, "~1.0.0"),
    ]);
    apply_without_overrides(&mut lockfile, &bumps, &BTreeMap::new());

    assert_eq!(specifier_of(lockfile.importers["."].dependencies.as_ref(), "foo"), "^1.2.0");
    let applied = bumps.applied.into_inner().expect("never poisoned");
    assert!(applied.manifests["."].contains(&(
        "foo".to_string(),
        DependencyGroup::Prod,
        "^1.2.0".to_string(),
    )));
    assert!(applied.manifests["."].contains(&(
        "foo".to_string(),
        DependencyGroup::Peer,
        "~1.2.0".to_string(),
    )));
}

/// The declared text is what the resolver read. When the lockfile entry
/// carries something else (an override replaced the declaration before
/// resolution) the entry is not the update's to move (pnpm/pnpm#12115).
#[test]
fn a_declaration_an_override_replaced_is_left_alone() {
    let mut lockfile = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.2.0
",
    );

    let bumps = bumps(&[("foo", DependencyGroup::Prod, "catalog:")]);
    apply_without_overrides(&mut lockfile, &bumps, &BTreeMap::new());

    assert_eq!(specifier_of(lockfile.importers["."].dependencies.as_ref(), "foo"), "^1.0.0");
    assert!(
        bumps.applied
            .into_inner()
            .expect("never poisoned")
            .is_empty(),
    );
}

/// Mirrors `update moves a declaration a range-scoped override does not claim`
/// on the TypeScript side. A range-scoped override claims one declaration of
/// an alias and not another, so ownership is decided per declared range: the
/// `devDependencies` entry the override matches stands, and the
/// `dependencies` entry it does not match is still the update's to move.
#[test]
fn a_range_scoped_override_claims_only_the_declaration_it_matches() {
    let overrides = parse_overrides(
        &HashMap::from([("foo@^1.0.0".to_string(), "1.0.0".to_string())]),
        &Catalogs::new(),
    )
    .expect("parse the overrides");
    let overrider = VersionsOverrider::new(&overrides, Path::new("/workspace"));
    let manifest = PackageManifest::from_value(
        PathBuf::from("package.json"),
        json!({
            "name": "my-app",
            "version": "1.0.0",
            "dependencies": { "foo": "^100.0.0" },
            "devDependencies": { "foo": "^1.0.0" },
        }),
    );
    let importer_manifests = BTreeMap::from([(".".to_string(), &manifest)]);
    let declarations = ImporterDeclarations {
        overrider: Some(&overrider),
        importer_manifests: &importer_manifests,
    };

    let mut lockfile = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      foo:
        specifier: ^100.0.0
        version: 100.1.0
    devDependencies:
      foo:
        specifier: ^1.0.0
        version: 1.1.0
",
    );

    let unclaimed = bumps(&[("foo", DependencyGroup::Prod, "^100.0.0")]);
    apply_manifest_spec_bumps(&mut lockfile, &unclaimed, &declarations);
    assert_eq!(specifier_of(lockfile.importers["."].dependencies.as_ref(), "foo"), "^100.1.0");

    let claimed = bumps(&[("foo", DependencyGroup::Dev, "^1.0.0")]);
    apply_manifest_spec_bumps(&mut lockfile, &claimed, &declarations);
    assert_eq!(specifier_of(lockfile.importers["."].dev_dependencies.as_ref(), "foo"), "^1.0.0");
    assert!(
        claimed.applied
            .into_inner()
            .expect("never poisoned")
            .is_empty(),
    );
}

/// The ranges the copy at `key` records for `foo`: its dependency range, its
/// optional one, and its peer one.
fn ranges_of_copy<'a>(lockfile: &'a Lockfile, key: &str) -> [Option<&'a str>; 3] {
    let metadata =
        &lockfile.packages.as_ref().expect("packages")[&key.parse().expect("parse the key")];
    let specifiers = metadata.specifiers.as_ref();
    [
        specifiers.and_then(|specifiers| specifiers.dependencies.as_ref()),
        specifiers.and_then(|specifiers| specifiers.optional_dependencies.as_ref()),
        metadata.peer_dependencies.as_ref(),
    ]
    .map(|recorded| {
        recorded
            .and_then(|recorded| recorded.get("foo"))
            .map(String::as_str)
    })
}

#[test]
fn a_bump_reaches_every_copy_of_the_project_and_no_other_package() {
    let mut lockfile = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    publishDirectory: dist
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.2.0
packages:
  self@file:.:
    resolution: {directory: ., type: directory}
    specifiers: {dependencies: {foo: ^1.0.0}}
    peerDependencies: {foo: ^1.0.0}
  self@file:dist:
    resolution: {directory: dist, type: directory}
    specifiers: {dependencies: {foo: ^1.0.0}}
  hooked@file:.:
    resolution: {directory: ., type: directory}
    specifiers: {dependencies: {foo: '>=1.0.0'}}
  other@file:other:
    resolution: {directory: other, type: directory}
    specifiers: {dependencies: {foo: ^1.0.0}}
",
    );

    let bumps = bumps(&[("foo", DependencyGroup::Prod, "^1.0.0")]);
    apply_without_overrides(&mut lockfile, &bumps, &BTreeMap::new());

    assert_eq!(ranges_of_copy(&lockfile, "self@file:."), [Some("^1.2.0"), None, Some("^1.0.0")]);
    assert_eq!(ranges_of_copy(&lockfile, "self@file:dist"), [Some("^1.2.0"), None, None]);
    assert_eq!(ranges_of_copy(&lockfile, "hooked@file:."), [Some(">=1.0.0"), None, None]);
    assert_eq!(ranges_of_copy(&lockfile, "other@file:other"), [Some("^1.0.0"), None, None]);
}

#[test]
fn a_peer_bump_moves_the_peer_range_of_a_copy() {
    let mut lockfile = lockfile(
        r"
lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.2.0
packages:
  self@file:.:
    resolution: {directory: ., type: directory}
    specifiers: {dependencies: {foo: ^1.0.0}}
    peerDependencies: {foo: ^1.0.0}
",
    );

    let bumps = bumps(&[("foo", DependencyGroup::Peer, "^1.0.0")]);
    apply_without_overrides(&mut lockfile, &bumps, &BTreeMap::new());

    assert_eq!(ranges_of_copy(&lockfile, "self@file:."), [Some("^1.0.0"), None, Some("^1.2.0")]);
}

/// A copy records the range from `dependencies` for a dependency that
/// `optionalDependencies` also declares, so a bump of the optional range
/// leaves the record alone.
#[test]
fn an_optional_bump_leaves_the_range_a_copy_takes_from_dependencies() {
    for (dependencies, recorded) in [(json!({}), "^1.2.0"), (json!({ "foo": "^1.0.0" }), "^1.0.0")]
    {
        let mut lockfile = lockfile(
            r"
lockfileVersion: '9.0'
importers:
  .:
    optionalDependencies:
      foo:
        specifier: ^1.0.0
        version: 1.2.0
packages:
  self@file:.:
    resolution: {directory: ., type: directory}
    specifiers: {optionalDependencies: {foo: ^1.0.0}}
",
        );
        let manifest = PackageManifest::from_value(
            PathBuf::from("package.json"),
            json!({
                "dependencies": dependencies,
                "optionalDependencies": { "foo": "^1.0.0" },
            }),
        );
        let importer_manifests = BTreeMap::from([(".".to_string(), &manifest)]);

        let bumps = bumps(&[("foo", DependencyGroup::Optional, "^1.0.0")]);
        apply_without_overrides(&mut lockfile, &bumps, &importer_manifests);

        assert_eq!(ranges_of_copy(&lockfile, "self@file:."), [None, Some(recorded), None]);
    }
}

/// Two projects claim the directory `lib/dist`: `lib`, which publishes from it,
/// and the project in it. `lib` describes its copies. `sibling` publishes from
/// `lib` without being above it, and describes only the copies recorded by a
/// path through it.
#[test]
fn a_copy_follows_the_project_that_describes_its_directory() {
    let importer = "dependencies: {foo: {specifier: ^1.0.0, version: 1.2.0}}";
    let old = [Some("^1.0.0"), None, None];
    let new = [Some("^1.2.0"), None, None];
    for (updated, lib_copy, dist_copy, sibling_copy) in
        [("lib", new, new, old), ("lib/dist", old, old, old), ("sibling", old, old, new)]
    {
        let mut lockfile = lockfile(&format!(
            r"
lockfileVersion: '9.0'
importers:
  lib: {{publishDirectory: dist, {importer}}}
  lib/dist: {{{importer}}}
  sibling: {{publishDirectory: build/../../lib, {importer}}}
  sibling/build: {{{importer}}}
packages:
  lib@file:lib:
    resolution: {{directory: lib, type: directory}}
    specifiers: {{dependencies: {{foo: ^1.0.0}}}}
  lib@file:lib/dist:
    resolution: {{directory: lib/dist, type: directory}}
    specifiers: {{dependencies: {{foo: ^1.0.0}}}}
  sibling@file:sibling/build/../../lib:
    resolution: {{directory: sibling/build/../../lib, type: directory}}
    specifiers: {{dependencies: {{foo: ^1.0.0}}}}
",
        ));
        let mut bumps = bumps(&[("foo", DependencyGroup::Prod, "^1.0.0")]);
        let targets = bumps.targets.remove(".").expect("the bump targets");
        bumps.targets.insert(updated.to_string(), targets);
        apply_without_overrides(&mut lockfile, &bumps, &BTreeMap::new());

        assert_eq!(ranges_of_copy(&lockfile, "lib@file:lib"), lib_copy, "{updated}");
        assert_eq!(ranges_of_copy(&lockfile, "lib@file:lib/dist"), dist_copy, "{updated}");
        let sibling = ranges_of_copy(&lockfile, "sibling@file:sibling/build/../../lib");
        assert_eq!(sibling, sibling_copy, "{updated}");
    }
}
