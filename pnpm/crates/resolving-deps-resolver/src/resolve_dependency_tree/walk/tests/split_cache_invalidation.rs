use super::super::{
    NodeKind,
    SeededPackage,
    edge_resolution::register_seeded_package,
};
use crate::{
    ParentPkgAliases,
    resolve_dependency_tree::{
        TreeCtx,
        test_support::manifest_result,
        workspace_ctx::{
            RecordedChildrenContext,
            WorkspaceTreeCtx,
            claim_children_owner,
            record_children,
            recorded_children_match,
            register_shadowable_dep_names,
        },
    },
    resolved_tree::ChildEdge,
};
use pnpm_resolving_resolver_base::ResolveOptions;
use rustc_hash::FxHashSet as HashSet;
use serde_json::json;
use std::sync::Arc;

#[test]
fn cache_invalidates_when_register_seeded_package_upgrades_manifest() {
    let workspace = Arc::new(WorkspaceTreeCtx::default().with_auto_install_peers(false));
    let ctx = TreeCtx::with_workspace(workspace, ResolveOptions::default());
    let pin = "pin".to_string();
    register_shadowable_dep_names(&ctx, [&pin]);

    let root_result = Arc::new(manifest_result(json!({ "name": "root", "version": "1.0.0" })));
    let plain_child = Arc::new(manifest_result(json!({ "name": "child", "version": "1.0.0" })));
    register_seeded_package(
        &ctx,
        SeededPackage {
            id: "root@1.0.0",
            result: &root_result,
            current_is_optional: false,
            kind: NodeKind::Branch,
        },
    )
    .unwrap();
    register_seeded_package(
        &ctx,
        SeededPackage {
            id: "child@1.0.0",
            result: &plain_child,
            current_is_optional: false,
            kind: NodeKind::Branch,
        },
    )
    .unwrap();

    let root_arc: Arc<str> = Arc::from("root@1.0.0");
    let child_arc: Arc<str> = Arc::from("child@1.0.0");
    let root_claim = claim_children_owner(&ctx, &root_arc, 5, &Arc::default(), HashSet::default());
    claim_children_owner(&ctx, &child_arc, 6, &Arc::default(), HashSet::default());
    record_children(
        &ctx,
        &root_arc,
        &root_claim.owner,
        vec![ChildEdge {
            alias: "child".to_string(),
            pkg_id: Arc::clone(&child_arc),
            optional: false,
        }],
        RecordedChildrenContext {
            peer_shadowed: Arc::default(),
            prior_key: None,
            reused: false,
            update_active: false,
            children_scope: ParentPkgAliases::root(HashSet::default()),
        },
    );
    let child_claim =
        claim_children_owner(&ctx, &child_arc, 5, &Arc::default(), HashSet::default());
    record_children(
        &ctx,
        &child_arc,
        &child_claim.owner,
        Vec::new(),
        RecordedChildrenContext {
            peer_shadowed: Arc::default(),
            prior_key: None,
            reused: false,
            update_active: false,
            children_scope: ParentPkgAliases::root(HashSet::default()),
        },
    );

    let query_target: Arc<str> = Arc::from("query-node@1.0.0");
    let query_owner = claim_children_owner(
        &ctx,
        &query_target,
        0,
        &Arc::new(vec![Arc::from("imp@1.0.0")]),
        HashSet::default(),
    )
    .owner;
    let ctx_with_pin = RecordedChildrenContext {
        peer_shadowed: Arc::default(),
        prior_key: None,
        reused: false,
        update_active: false,
        children_scope: ParentPkgAliases::root(HashSet::from_iter([pin])),
    };
    assert!(recorded_children_match(&ctx, "root@1.0.0", &query_owner, &ctx_with_pin));

    let upgraded_child = Arc::new(manifest_result(json!({
        "name": "child",
        "version": "1.0.0",
        "dependencies": { "pin": "1.0.0" },
        "peerDependencies": { "pin": "^1.0.0" },
    })));
    register_seeded_package(
        &ctx,
        SeededPackage {
            id: "child@1.0.0",
            result: &upgraded_child,
            current_is_optional: false,
            kind: NodeKind::Branch,
        },
    )
    .unwrap();
    assert!(
        !recorded_children_match(&ctx, "root@1.0.0", &query_owner, &ctx_with_pin),
        "upgraded manifest through register_seeded_package invalidates cached summary",
    );
}
