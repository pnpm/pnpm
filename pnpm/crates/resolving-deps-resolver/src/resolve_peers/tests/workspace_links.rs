use super::super::{
    ImporterPeerInput,
    ResolvePeersOptions,
    WorkspacePeerSettings,
    resolve_peers,
    resolve_peers_workspace,
    test_support::{
        linked_package,
        package,
        tree_node,
    },
};
use crate::{
    node_id::NodeId,
    resolved_tree::{
        DirectDep,
        ResolvedTree,
    },
};
use pnpm_deps_path::DepPath;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};
use std::collections::BTreeMap;

/// Same as [`pruned_hoisted_provider_falls_back_to_root_resolution`] but
/// through the multi-importer entry point.
#[test]
fn pruned_hoisted_provider_falls_back_in_workspace_pass() {
    let prov = NodeId::leaf("prov@1.0.0");
    let consumer = NodeId::next();

    let importer = ImporterPeerInput {
        declared_direct_dependencies: HashSet::default(),
        explicitly_requested_direct_dependencies: HashSet::default(),
        id: ".".to_string(),
        direct: vec![
            DirectDep {
                alias: "consumer".to_string(),
                node_id: consumer.clone(),
                id: "consumer@1.0.0".into(),
            },
            DirectDep { alias: "prov".to_string(), node_id: prov.clone(), id: "prov@1.0.0".into() },
        ],
        root_dir: std::path::PathBuf::from("/repo"),
        modules_dir: None,
        rejected_optional_peers: HashSet::default(),
        hoisted_peer_provider_node_ids: HashSet::default(),
    };
    let mut tree = ResolvedTree {
        direct: Vec::new(),
        packages: HashMap::from_iter([
            ("prov@1.0.0".into(), package("prov", "1.0.0", &[], true)),
            ("consumer@1.0.0".into(), package("consumer", "1.0.0", &[("prov", "*")], false)),
        ]),
        dependencies_tree: HashMap::from_iter([
            (prov.clone(), tree_node("prov@1.0.0", BTreeMap::new(), 1)),
            (consumer, tree_node("consumer@1.0.0", BTreeMap::new(), 0)),
        ]),
        all_peer_dep_names: HashSet::from_iter(["prov".to_string()]),
        policy_violations: Vec::new(),
        applied_patches: HashSet::default(),
        children_by_id: HashMap::default(),
    };

    let result = resolve_peers_workspace(
        &mut tree,
        &[importer],
        std::path::Path::new("/repo"),
        WorkspacePeerSettings::default(),
        ResolvePeersOptions {
            scope: crate::PeerResolutionScope {
                hoisted_peer_provider_node_ids: HashSet::from_iter([prov]),
                ..Default::default()
            },
            ..ResolvePeersOptions::default()
        },
    );

    assert_eq!(
        result.direct_dependencies_by_importer
            .get(".")
            .and_then(|deps| deps.get("prov")),
        Some(&DepPath::from("prov@1.0.0")),
        "the pruned provider must get a depPath from the fallback",
    );
    assert!(
        result.graph.contains_key(&DepPath::from("consumer@1.0.0(prov@1.0.0)")),
        "the consumer must bind the fallback-resolved provider: {:#?}",
        result.graph.keys().collect::<Vec<_>>(),
    );
}

#[test]
fn single_importer_link_is_rendered_relative_to_project_root() {
    let shared = NodeId::leaf("link:packages/shared");
    let mut tree = ResolvedTree {
        direct: vec![DirectDep {
            alias: "shared".to_string(),
            node_id: shared.clone(),
            id: "link:packages/shared".into(),
        }],
        packages: HashMap::from_iter([(
            "link:packages/shared".into(),
            linked_package("shared", "link:packages/shared", "packages/shared"),
        )]),
        dependencies_tree: HashMap::from_iter([(
            shared,
            tree_node("link:packages/shared", BTreeMap::new(), -1),
        )]),
        all_peer_dep_names: HashSet::default(),
        policy_violations: Vec::new(),
        applied_patches: HashSet::default(),
        children_by_id: HashMap::default(),
    };

    let result = resolve_peers(
        &mut tree,
        ResolvePeersOptions {
            project_dir: Some(std::path::PathBuf::from("/repo/apps/nested/app")),
            links: crate::PeerLinkOptions {
                lockfile_dir: Some(std::path::PathBuf::from("/repo")),
                ..Default::default()
            },
            ..ResolvePeersOptions::default()
        },
    );

    assert_eq!(
        result.direct_dependencies_by_alias["shared"].as_str(),
        "link:../../../packages/shared",
    );
}
