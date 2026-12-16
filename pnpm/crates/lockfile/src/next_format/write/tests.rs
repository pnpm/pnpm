use super::next_sections;
use crate::{
    ComVer,
    ImporterDepVersion,
    Lockfile,
    LockfileResolution,
    NextFormatError,
    PackageKey,
    PackageMetadata,
    PkgName,
    ProjectSnapshot,
    RegistryResolution,
    ResolvedDependencySpec,
    SnapshotDepRef,
    SnapshotEntry,
    next_format::{
        RestoreContext,
        restore_sections,
    },
};
use pretty_assertions::assert_eq;
use std::collections::HashMap;

fn pkg_key(name: &str, version: &str) -> PackageKey {
    format!("{name}@{version}").parse().expect("valid package key")
}

fn pkg_name(name: &str) -> PkgName {
    PkgName::parse(name).expect("valid package name")
}

fn plain_ref(version: &str) -> SnapshotDepRef {
    SnapshotDepRef::Plain(version.parse().expect("valid version"))
}

fn registry_meta(peers: &[&str]) -> PackageMetadata {
    let peer_dependencies = (!peers.is_empty()).then(|| {
        peers
            .iter()
            .map(|name| ((*name).to_string(), "*".to_string()))
            .collect()
    });
    PackageMetadata {
        resolution: LockfileResolution::Registry(RegistryResolution {
            integrity: "sha512-AAAA".parse().expect("valid integrity"),
            revision: None,
        }),
        version: None,
        engines: None,
        cpu: None,
        os: None,
        libc: None,
        deprecated: None,
        has_bin: None,
        prepare: None,
        bundled_dependencies: None,
        peer_dependencies,
        peer_dependencies_meta: None,
        specifiers: None,
    }
}

fn lockfile_with_legacy_unbound_chain(length: usize) -> Lockfile {
    let mut packages = HashMap::new();
    let mut snapshots = HashMap::new();
    for i in 0..length {
        let key = pkg_key(&format!("node-{i}"), "1.0.0");
        packages.insert(key.clone(), registry_meta(&["ghost-peer"]));
        let dependencies = (i + 1 < length).then(|| {
            HashMap::from([(pkg_name(&format!("node-{}", i + 1)), plain_ref("1.0.0"))])
        });
        let transitive_peer_dependencies =
            (i % 2 == 0).then(|| vec!["extra-legacy-peer".to_string()]);
        snapshots.insert(
            key,
            SnapshotEntry {
                dependencies,
                transitive_peer_dependencies,
                ..SnapshotEntry::default()
            },
        );
    }
    let importers = HashMap::from([(
        ".".to_string(),
        ProjectSnapshot {
            dependencies: Some(HashMap::from([(
                pkg_name("node-0"),
                ResolvedDependencySpec {
                    specifier: "1.0.0".to_string(),
                    version: ImporterDepVersion::Regular("1.0.0".parse().expect("valid ver")),
                },
            )])),
            ..ProjectSnapshot::default()
        },
    )]);
    Lockfile {
        lockfile_version: ComVer::new(13, 0).try_into().expect("valid version"),
        settings: None,
        catalogs: None,
        overrides: None,
        package_extensions_checksum: None,
        pnpmfile_checksum: None,
        ignored_optional_dependencies: None,
        patched_dependencies: None,
        importers,
        packages: Some(packages),
        snapshots: Some(snapshots),
        time: None,
        extra: indexmap::IndexMap::new(),
    }
}

#[test]
fn legacy_unbound_peer_overrides_round_trip_cleanly() {
    let lockfile = lockfile_with_legacy_unbound_chain(40);
    let sections = next_sections(&lockfile).expect("convert to next sections");
    let context = RestoreContext {
        packages: lockfile.packages.as_ref(),
        settings: lockfile.settings.as_ref(),
        patched_dependencies: lockfile.patched_dependencies.as_ref(),
    };
    let restored = restore_sections(&sections, context);
    assert_eq!(restored.snapshots, lockfile.snapshots);
    assert_eq!(restored.importers, lockfile.importers);
}

#[test]
fn disambiguated_references_and_unbound_overrides_round_trip_together() {
    let mut lockfile = Lockfile::parse(
        r"lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      child:
        specifier: 1.0.0
        version: 1.0.0(react@17.0.0)
      parent:
        specifier: 1.0.0
        version: 1.0.0
      react:
        specifier: 17.0.0
        version: 17.0.0
packages:
  child@1.0.0:
    resolution: {integrity: sha512-AAAA}
    peerDependencies:
      react: '*'
      missing-peer: '*'
  parent@1.0.0:
    resolution: {integrity: sha512-BBBB}
  react@17.0.0:
    resolution: {integrity: sha512-CCCC}
  react@18.0.0:
    resolution: {integrity: sha512-DDDD}
snapshots:
  child@1.0.0(react@17.0.0):
    dependencies:
      react: 17.0.0
  child@1.0.0(react@18.0.0):
    dependencies:
      react: 18.0.0
  parent@1.0.0:
    dependencies:
      child: 1.0.0(react@18.0.0)
  react@17.0.0: {}
  react@18.0.0: {}
",
        std::path::Path::new("pnpm-lock.yaml"),
    )
    .expect("parse")
    .expect("content");
    lockfile.lockfile_version = ComVer::new(13, 0).try_into().expect("v13");
    let sections = next_sections(&lockfile).expect("convert to next sections");
    let context = RestoreContext {
        packages: lockfile.packages.as_ref(),
        settings: lockfile.settings.as_ref(),
        patched_dependencies: lockfile.patched_dependencies.as_ref(),
    };
    let restored = restore_sections(&sections, context);
    assert_eq!(restored.snapshots, lockfile.snapshots);
    assert_eq!(restored.importers, lockfile.importers);
}

#[test]
fn missing_bound_transitive_peer_still_fails_round_trip() {
    let mut lockfile = Lockfile::parse(
        r"lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      parent:
        specifier: 1.0.0
        version: 1.0.0(peer@1.0.0)
packages:
  parent@1.0.0:
    resolution: {integrity: sha512-AAAA}
  child@1.0.0:
    resolution: {integrity: sha512-BBBB}
    peerDependencies:
      peer: '*'
  peer@1.0.0:
    resolution: {integrity: sha512-CCCC}
snapshots:
  parent@1.0.0(peer@1.0.0):
    dependencies:
      child: 1.0.0(peer@1.0.0)
  child@1.0.0(peer@1.0.0):
    dependencies:
      peer: 1.0.0
  peer@1.0.0: {}
",
        std::path::Path::new("pnpm-lock.yaml"),
    )
    .expect("parse")
    .expect("content");
    lockfile.lockfile_version = ComVer::new(13, 0).try_into().expect("v13");
    let err = next_sections(&lockfile).expect_err("missing bound transitivePeerDependencies");
    assert!(matches!(err, NextFormatError::NotRepresentable { .. }), "{err:?}");
}
