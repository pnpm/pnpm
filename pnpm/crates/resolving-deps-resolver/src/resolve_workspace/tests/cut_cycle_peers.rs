//! Peers of a cycle member that an importer reaches only through an edge the
//! peer walk cuts. `inner` sorts before `outer`, so the walk of `outer` drops
//! its edge to `inner`.

use super::{
    RecordingResolver,
    caret_entry,
    fake_manifest,
    fake_result,
    importer_opts,
    workspace_opts,
};
use crate::{
    dependencies_graph::{
        ParentChain,
        PeerDependencyIssues,
    },
    resolve_workspace::{
        ResolveWorkspaceResult,
        WorkspaceImporter,
        resolve_workspace,
    },
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_resolving_resolver_base::ResolveResult;
use pretty_assertions::assert_eq;
use rustc_hash::FxHashMap as HashMap;
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AutoInstallPeers {
    On,
    Off,
}

fn cycle_table(
    outer_deps: &serde_json::Value,
    inner: serde_json::Value,
) -> HashMap<(String, String), ResolveResult> {
    let react = |version| {
        fake_result(
            "react",
            version,
            None,
            serde_json::json!({ "name": "react", "version": version }),
        )
    };
    HashMap::from_iter([
        caret_entry(
            "outer",
            serde_json::json!({ "name": "outer", "version": "1.0.0", "dependencies": outer_deps }),
        ),
        caret_entry("inner", inner),
        caret_entry(
            "wrapper",
            serde_json::json!({
                "name": "wrapper",
                "version": "1.0.0",
                "dependencies": { "outer": "^1.0.0" },
            }),
        ),
        (("react".to_string(), "^18.0.0".to_string()), react("18.0.0")),
        (("react".to_string(), "18.0.0".to_string()), react("18.0.0")),
        (("react".to_string(), "17.0.2".to_string()), react("17.0.2")),
    ])
}

fn inner_with_react_peer() -> serde_json::Value {
    serde_json::json!({
        "name": "inner",
        "version": "1.0.0",
        "dependencies": { "outer": "^1.0.0" },
        "peerDependencies": { "react": "^18.0.0" },
    })
}

async fn resolve(
    table: HashMap<(String, String), ResolveResult>,
    importers: &[(&str, serde_json::Value)],
    auto_install_peers: AutoInstallPeers,
) -> ResolveWorkspaceResult {
    let resolver = RecordingResolver { table, seen: Mutex::new(HashMap::default()) };
    let manifests: Vec<_> = importers
        .iter()
        .map(|(id, deps)| ((*id).to_string(), fake_manifest(deps.clone())))
        .collect();
    let importers: Vec<_> = manifests
        .iter()
        .map(|(id, (_, manifest))| WorkspaceImporter { id: id.clone(), manifest })
        .collect();
    let auto_install_peers = auto_install_peers == AutoInstallPeers::On;
    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = auto_install_peers;
    resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |importer| {
        let mut opts = importer_opts(std::path::PathBuf::from("/repo").join(&importer.id), None);
        opts.peers.auto_install_peers = auto_install_peers;
        opts
    })
    .await
    .expect("resolve workspace")
}

/// The parent chain of every issue.
fn parent_chains(issues: &PeerDependencyIssues) -> Vec<Vec<String>> {
    let missing = issues.missing
        .values()
        .flatten()
        .map(|issue| &issue.parents);
    let bad = issues.bad
        .values()
        .flatten()
        .map(|issue| &issue.parents);
    let names = |parents: &ParentChain| {
        parents.0
            .to_root_vec()
            .iter()
            .map(ToString::to_string)
            .collect()
    };
    missing.chain(bad).map(names).collect()
}

/// The instances of `name` in the graph.
fn instances<'a>(result: &'a ResolveWorkspaceResult, name: &str) -> Vec<&'a str> {
    let prefix = format!("{name}@");
    let mut instances: Vec<_> = result.peers.graph
        .keys()
        .map(pnpm_deps_path::DepPath::as_str)
        .filter(|dep_path| dep_path.starts_with(&prefix))
        .collect();
    instances.sort_unstable();
    instances
}

#[tokio::test]
async fn auto_installs_a_peer_declared_behind_a_cut_edge() {
    for entry in ["outer", "wrapper"] {
        let result = resolve(
            cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_react_peer()),
            &[(".", serde_json::json!({ entry: "^1.0.0" }))],
            AutoInstallPeers::On,
        )
        .await;
        assert_eq!(instances(&result, "react"), ["react@18.0.0"], "entered at {entry}");
        assert_eq!(
            instances(&result, "inner"),
            ["inner@1.0.0(react@18.0.0)"],
            "entered at {entry}",
        );
        assert!(result.peers.peer_dependency_issues_by_importer.is_empty(), "entered at {entry}");
    }
}

#[tokio::test]
async fn reports_a_missing_peer_declared_behind_a_cut_edge() {
    let result = resolve(
        cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_react_peer()),
        &[(".", serde_json::json!({ "outer": "^1.0.0" }))],
        AutoInstallPeers::Off,
    )
    .await;
    let issues = &result.peers.peer_dependency_issues_by_importer["."];
    let missing = &issues.missing["react"];
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].wanted_range, "^18.0.0");
    assert_eq!(missing[0].parents.0.to_root_vec(), ["outer".into(), "inner".into()]);
}

#[tokio::test]
async fn reports_a_bad_peer_version_behind_a_cut_edge() {
    let result = resolve(
        cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_react_peer()),
        &[(".", serde_json::json!({ "outer": "^1.0.0", "react": "17.0.2" }))],
        AutoInstallPeers::On,
    )
    .await;
    let issues = &result.peers.peer_dependency_issues_by_importer["."];
    assert_eq!(issues.bad["react"].len(), 1);
    assert_eq!(issues.bad["react"][0].found_version, "17.0.2");
}

/// The package next to the cut edge provides the peer, so the importer needs
/// no copy of its own.
#[tokio::test]
async fn binds_a_peer_provided_next_to_the_cut_edge() {
    for auto_install_peers in [AutoInstallPeers::On, AutoInstallPeers::Off] {
        let result = resolve(
            cycle_table(
                &serde_json::json!({ "inner": "^1.0.0", "react": "^18.0.0" }),
                inner_with_react_peer(),
            ),
            &[(".", serde_json::json!({ "outer": "^1.0.0", "react": "17.0.2" }))],
            auto_install_peers,
        )
        .await;
        assert_eq!(instances(&result, "inner"), ["inner@1.0.0(react@18.0.0)"]);
        assert!(result.peers.peer_dependency_issues_by_importer.is_empty());
    }
}

#[tokio::test]
async fn does_not_auto_install_a_peer_provided_next_to_the_cut_edge() {
    let result = resolve(
        cycle_table(
            &serde_json::json!({ "inner": "^1.0.0", "react": "17.0.2" }),
            serde_json::json!({
                "name": "inner",
                "version": "1.0.0",
                "dependencies": { "outer": "^1.0.0" },
                "peerDependencies": { "react": "17.0.2" },
            }),
        ),
        &[(".", serde_json::json!({ "outer": "^1.0.0" }))],
        AutoInstallPeers::On,
    )
    .await;
    assert_eq!(instances(&result, "inner"), ["inner@1.0.0(react@17.0.2)"]);
    assert_eq!(instances(&result, "react"), ["react@17.0.2"]);
    assert!(result.peers.peer_dependency_issues_by_importer.is_empty());
}

/// Every project that lacks the peer installs its own copy, as for a peer
/// outside a cycle.
#[tokio::test]
async fn auto_installs_the_peer_for_every_importer() {
    let result = resolve(
        cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_react_peer()),
        &[
            ("a", serde_json::json!({ "outer": "^1.0.0" })),
            ("b", serde_json::json!({ "wrapper": "^1.0.0" })),
        ],
        AutoInstallPeers::On,
    )
    .await;
    for importer in ["a", "b"] {
        let direct = &result.peers.direct_dependencies_by_importer[importer];
        assert_eq!(
            direct.get("react").map(pnpm_deps_path::DepPath::as_str),
            Some("react@18.0.0"),
            "importer {importer}",
        );
    }
    assert_eq!(instances(&result, "inner"), ["inner@1.0.0(react@18.0.0)"]);
}

/// A package only `inner` depends on is behind the same cut edge.
#[tokio::test]
async fn auto_installs_a_peer_declared_below_the_cut_target() {
    let mut table = cycle_table(
        &serde_json::json!({ "inner": "^1.0.0" }),
        serde_json::json!({
            "name": "inner",
            "version": "1.0.0",
            "dependencies": { "outer": "^1.0.0", "leaf": "^1.0.0" },
        }),
    );
    table.extend([caret_entry(
        "leaf",
        serde_json::json!({
            "name": "leaf",
            "version": "1.0.0",
            "peerDependencies": { "react": "^18.0.0" },
        }),
    )]);
    let result =
        resolve(table, &[(".", serde_json::json!({ "outer": "^1.0.0" }))], AutoInstallPeers::On)
            .await;
    assert_eq!(instances(&result, "leaf"), ["leaf@1.0.0(react@18.0.0)"]);
    assert_eq!(instances(&result, "inner"), ["inner@1.0.0(react@18.0.0)"]);
}

/// Both projects link the one instance of `inner`, so both get its issue.
#[tokio::test]
async fn reports_the_peer_for_every_importer() {
    for (react, is_missing) in [(None, true), (Some("17.0.2"), false)] {
        let mut dependencies = serde_json::json!({ "outer": "^1.0.0" });
        if let Some(react) = react {
            dependencies["react"] = react.into();
        }
        let mut wrapped = dependencies.clone();
        wrapped["wrapper"] = "^1.0.0".into();
        wrapped
            .as_object_mut()
            .unwrap()
            .remove("outer");
        let result = resolve(
            cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_react_peer()),
            &[("a", dependencies.clone()), ("b", dependencies), ("c", wrapped)],
            AutoInstallPeers::Off,
        )
        .await;
        for (importer, chain) in [
            ("a", &["outer", "inner"][..]),
            ("b", &["outer", "inner"]),
            ("c", &["wrapper", "outer", "inner"]),
        ] {
            let issues = &result.peers.peer_dependency_issues_by_importer[importer];
            assert_eq!(parent_chains(issues), [chain], "importer {importer}");
            assert_eq!(issues.missing.contains_key("react"), is_missing, "importer {importer}");
            assert_eq!(issues.bad.contains_key("react"), !is_missing, "importer {importer}");
        }
    }
}

/// `z` depends on `m` and `n`, both depend on `z`, and `n` has `m` as a peer.
#[tokio::test]
async fn binds_a_peer_provided_by_another_cut_edge() {
    let table = HashMap::from_iter([
        caret_entry(
            "z",
            serde_json::json!({
                "name": "z",
                "version": "1.0.0",
                "dependencies": { "m": "^1.0.0", "n": "^1.0.0" },
            }),
        ),
        caret_entry(
            "m",
            serde_json::json!({
                "name": "m",
                "version": "1.0.0",
                "dependencies": { "z": "^1.0.0" },
            }),
        ),
        caret_entry(
            "n",
            serde_json::json!({
                "name": "n",
                "version": "1.0.0",
                "dependencies": { "z": "^1.0.0" },
                "peerDependencies": { "m": "^1.0.0" },
            }),
        ),
    ]);
    for auto_install_peers in [AutoInstallPeers::On, AutoInstallPeers::Off] {
        let result = resolve(
            table.clone(),
            &[(".", serde_json::json!({ "z": "^1.0.0" }))],
            auto_install_peers,
        )
        .await;
        assert_eq!(instances(&result, "n"), ["n@1.0.0(m@1.0.0)"]);
        assert!(result.peers.peer_dependency_issues_by_importer.is_empty());
        let direct = &result.peers.direct_dependencies_by_importer["."];
        assert_eq!(direct.keys().collect::<Vec<_>>(), ["z"]);
    }
}

/// `n` is queued behind the cut-only `m` that leads to it. Walking `n` first
/// would leave `m` a cached subtree without the mismatch.
#[tokio::test]
async fn reports_a_bad_peer_version_below_a_cut_target_with_its_own_cut_edge() {
    let package = |name: &str, dependencies: serde_json::Value| serde_json::json!({ "name": name, "version": "1.0.0", "dependencies": dependencies });
    let mut inner = package("n", serde_json::json!({ "z": "^1.0.0" }));
    inner["peerDependencies"] = serde_json::json!({ "react": "^18.0.0" });
    let mut table = cycle_table(&serde_json::json!({}), inner_with_react_peer());
    table.extend([
        caret_entry("z", package("z", serde_json::json!({ "m": "^1.0.0", "n": "^1.0.0" }))),
        caret_entry("m", package("m", serde_json::json!({ "n": "^1.0.0" }))),
        caret_entry("n", inner),
    ]);
    let result = resolve(
        table,
        &[(".", serde_json::json!({ "z": "^1.0.0", "react": "17.0.2" }))],
        AutoInstallPeers::Off,
    )
    .await;
    let issues = &result.peers.peer_dependency_issues_by_importer["."];
    assert_eq!(issues.bad["react"][0].found_version, "17.0.2");
}
