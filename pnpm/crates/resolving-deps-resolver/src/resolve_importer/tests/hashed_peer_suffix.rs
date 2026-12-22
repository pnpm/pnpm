use super::{
    super::locked_peers::test_utils::importer_locked_peer_versions,
    peer_context_lockfile,
    peer_declaring_metadata,
    plain_dependency,
    snapshot_with_dependencies,
};
use pnpm_resolving_resolver_base::ResolveOptions;
use pretty_assertions::assert_eq;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::str::FromStr;

/// `consumer` declares `peer`, whose own suffix names `nested`. It
/// resolves the undeclared `transitive` through `child`, while
/// `own-dep-child` also declares `transitive` as a peer and resolves
/// `transitive@1.0.0` from its own dependencies without binding it as a
/// peer, and `deep` through `wrapper`, which only passes it on to `leaf`.
fn consumer_lockfile(consumer_version: &str) -> pnpm_lockfile::Lockfile {
    let mut consumer = snapshot_with_dependencies([
        ("peer", plain_dependency("1.0.0(nested@3.0.0)")),
        ("child", plain_dependency("1.0.0(transitive@2.0.0)")),
        ("own-dep-child", plain_dependency("1.0.0")),
        ("wrapper", plain_dependency("1.0.0(deep@4.0.0)")),
    ]);
    consumer.transitive_peer_dependencies =
        Some(vec!["deep".to_string(), "transitive".to_string()]);
    let mut wrapper = snapshot_with_dependencies([("leaf", plain_dependency("1.0.0(deep@4.0.0)"))]);
    wrapper.transitive_peer_dependencies = Some(vec!["deep".to_string()]);
    let mut lockfile = peer_context_lockfile(
        Some(("consumer@1.0.0", peer_declaring_metadata(["peer"]))),
        [
            (&format!("consumer@{consumer_version}"), consumer),
            (
                "peer@1.0.0(nested@3.0.0)",
                snapshot_with_dependencies([("nested", plain_dependency("3.0.0"))]),
            ),
            (
                "child@1.0.0(transitive@2.0.0)",
                snapshot_with_dependencies([("transitive", plain_dependency("2.0.0"))]),
            ),
            (
                "own-dep-child@1.0.0",
                snapshot_with_dependencies([("transitive", plain_dependency("1.0.0"))]),
            ),
            ("wrapper@1.0.0(deep@4.0.0)", wrapper),
            (
                "leaf@1.0.0(deep@4.0.0)",
                snapshot_with_dependencies([("deep", plain_dependency("4.0.0"))]),
            ),
        ],
    );
    let packages = lockfile.packages.get_or_insert_default();
    for (key, peer) in [
        ("peer@1.0.0", "nested"),
        ("child@1.0.0", "transitive"),
        ("own-dep-child@1.0.0", "transitive"),
        ("leaf@1.0.0", "deep"),
    ] {
        packages.insert(
            pnpm_lockfile::PkgNameVerPeer::from_str(key).unwrap(),
            peer_declaring_metadata([peer]),
        );
    }
    lockfile.importers.insert(
        "app".to_string(),
        serde_json::from_value(serde_json::json!({
            "dependencies": {
                "consumer": { "specifier": "1.0.0", "version": consumer_version },
            },
        }))
        .unwrap(),
    );
    lockfile
}

/// `dedupe` can rewrite a key between its spelled-out and hashed forms,
/// so both must pin the same peers or the next run resolves differently
/// (pnpm/pnpm#16331).
#[test]
fn hashed_and_explicit_suffixes_pin_the_same_peers() {
    let suffix = "(deep@4.0.0)(peer@1.0.0(nested@3.0.0))(transitive@2.0.0)";
    let explicit = consumer_lockfile(&format!("1.0.0{suffix}"));
    let hashed_suffix = pnpm_lockfile::PeerBindings::from_suffix(suffix)
        .unwrap()
        .to_suffix(20)
        .unwrap();
    let hashed = consumer_lockfile(&format!("1.0.0{hashed_suffix}"));

    let expected = HashMap::from_iter(
        [("peer", "1.0.0"), ("nested", "3.0.0"), ("transitive", "2.0.0"), ("deep", "4.0.0")].map(
            |(name, version)| (name.to_string(), HashSet::from_iter([version.to_string()])),
        ),
    );
    assert_eq!(importer_locked_peer_versions(Some(&explicit), "app", |_| true), expected);
    assert_eq!(importer_locked_peer_versions(Some(&hashed), "app", |_| true), expected);
}

#[test]
fn production_pins_preserve_undiscovered_hashed_and_nested_peers() {
    use crate::{
        resolve_dependency_tree::TreeCtx,
        resolve_importer::locked_peers::LockedPeers,
    };
    use std::sync::Arc;

    let suffix = "(deep@4.0.0)(peer@1.0.0(nested@3.0.0))(transitive@2.0.0)";
    let hashed = pnpm_lockfile::PeerBindings::from_suffix(suffix)
        .unwrap()
        .to_suffix(1)
        .unwrap();
    let expected = HashMap::from_iter(
        [("peer", "1.0.0"), ("nested", "3.0.0"), ("transitive", "2.0.0"), ("deep", "4.0.0")].map(
            |(name, version)| (name.to_string(), HashSet::from_iter([version.to_string()])),
        ),
    );
    for suffix in [suffix.to_string(), hashed] {
        for importer in ["app", "new-project"] {
            let lockfile = consumer_lockfile(&format!("1.0.0{suffix}"));
            let workspace = Arc::new(
                crate::WorkspaceTreeCtx::default().with_wanted_lockfile(Some(Arc::new(lockfile))),
            );
            let ctx = TreeCtx::with_workspace(Arc::clone(&workspace), ResolveOptions::default());
            let retained =
                HashMap::from_iter([("consumer".parse().unwrap(), Arc::from("consumer@1.0.0"))]);
            let pins = LockedPeers::for_importer(&ctx, importer, retained);
            assert_eq!(pins.versions(&workspace).as_ref(), &expected, "{suffix}, {importer}");
        }
    }
}
