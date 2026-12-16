use super::splice_lowered_maps;
use pretty_assertions::assert_eq;
use serde_json::json;

/// A prefix-matching string that doesn't name an unconsumed stash
/// entry is data, not a marker: it stays put, the real markers still
/// splice, and the caller's `remaining` count exposes any theft.
#[test]
fn splice_ignores_decoy_markers() {
    let nonce = "\u{f8ff}pacquet-lowered-map:42:";
    let decoy_high = format!("{nonce}7");
    let decoy_text = format!("{nonce}not-an-index");
    let mut document = json!({
        "a": decoy_high,
        "b": decoy_text,
        "c": format!("{nonce}0"),
    });
    let mut maps = vec![Some(json!({"real": true}))];
    let mut remaining = maps.len();
    splice_lowered_maps(&mut document, nonce, &mut maps, &mut remaining);
    assert_eq!(remaining, 0);
    assert_eq!(document, json!({ "a": decoy_high, "b": decoy_text, "c": {"real": true} }));
}

/// Each stash entry splices at most once; a repeat of a marker is
/// data. And an entry whose marker never surfaces leaves `remaining`
/// non-zero, which sends [`super::to_string`] back to the serial
/// lowering instead of emitting a document with a hole.
#[test]
fn duplicate_markers_and_missing_markers_are_survivable() {
    let nonce = "\u{f8ff}pacquet-lowered-map:42:";
    let mut document = json!({
        "a": format!("{nonce}0"),
        "z": format!("{nonce}0"),
    });
    let mut maps = vec![Some(json!({"real": true})), Some(json!({"orphaned": true}))];
    let mut remaining = maps.len();
    splice_lowered_maps(&mut document, nonce, &mut maps, &mut remaining);
    assert_eq!(remaining, 1, "the orphaned entry's marker never surfaced");
    assert_eq!(document["a"], json!({"real": true}));
    assert_eq!(document["z"], json!(format!("{nonce}0")), "the repeat stays data");
}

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

#[test]
fn parallel_lowering_keeps_the_runtime_spelling() {
    #[derive(serde::Serialize)]
    struct Document {
        #[serde(serialize_with = "super::sorted_map")]
        versions: std::collections::HashMap<String, crate::PkgVerPeer>,
    }
    let runtime: crate::PkgVerPeer = "runtime:22.0.0".parse().expect("parse a runtime version");
    let document = Document {
        versions: (0..super::PARALLEL_LOWERING_THRESHOLD * 4)
            .map(|index| (format!("tool-{index}"), runtime.clone()))
            .collect(),
    };
    let next = super::to_next_format_string(&document).expect("serialize the document");
    assert!(!next.contains("runtime:"), "{next}");
    assert_eq!(next.matches("tool:22.0.0").count(), document.versions.len());
    let v9 = super::to_string(&document).expect("serialize the document");
    assert!(!v9.contains("tool:"), "{v9}");
}

#[test]
fn a_v9_write_inside_a_tool_scope_keeps_the_runtime_spelling() {
    let runtime: crate::PkgVerPeer = "runtime:22.0.0".parse().expect("parse a runtime version");
    let written = crate::RuntimeSpelling::Tool
        .scope(|| super::to_string(&runtime))
        .expect("serialize the version");
    assert_eq!(written.trim(), "runtime:22.0.0");
}
