use pretty_assertions::assert_eq;

#[test]
fn with_version_matches_cloned_serialization_for_all_fields() {
    let yaml = "\
lockfileVersion: '13.0'
settings:
  autoInstallPeers: true
  dedupePeers: true
  excludeLinksFromLockfile: false
  addMissingPeerTypes: true
  injectWorkspacePackages: true
  peersSuffixMaxLength: 500
  autoDedupe: false
  dedupeInjectedDeps: true
  dedupePeerDependents: true
  linkWorkspacePackages: false
catalogs:
  default:
    foo:
      specifier: ^1.0.0
      version: 1.0.0
overrides:
  bar: 2.0.0
packageExtensionsChecksum: sha256-ext
pnpmfileChecksum: sha256-hook
ignoredOptionalDependencies:
  - fsevents
patchedDependencies:
  bar@2.0.0: sha256-patch
projects:
  .:
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.0.0
packages:
  foo@1.0.0:
    resolution:
      integrity: sha512-foo
snapshots:
  foo@1.0.0: {}
time:
  foo@1.0.0: '2026-01-01T00:00:00.000Z'
customTool:
  enabled: true
";
    let lockfile = crate::Lockfile::parse(yaml, std::path::Path::new("pnpm-lock.yaml"))
        .expect("parse lockfile")
        .expect("non-empty lockfile");
    let v9 = crate::LockfileFormat::V9.version();
    let mut cloned = lockfile.clone();
    cloned.lockfile_version = v9;

    assert_eq!(
        serde_json::to_string(&lockfile.with_version(v9)).expect("serialize with_version"),
        serde_json::to_string(&cloned).expect("serialize cloned"),
    );
}
