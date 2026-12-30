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
use pnpm_deps_path::DepPath;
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
    assert_eq!(issues.bad["react"].len(), 1);
    assert_eq!(issues.bad["react"][0].found_version, "17.0.2");
}

fn inner_with_any_react_peer() -> serde_json::Value {
    serde_json::json!({
        "name": "inner",
        "version": "1.0.0",
        "dependencies": { "outer": "^1.0.0" },
        "peerDependencies": { "react": "*" },
    })
}

/// The React version `inner` binds when `importer` reaches it through the cut
/// edge of `outer`.
fn react_behind_the_cut_edge(result: &ResolveWorkspaceResult, importer: &str) -> String {
    let outer = &result.peers.direct_dependencies_by_importer[importer]["outer"];
    let inner = &result.peers.graph[outer].edges.children["inner"];
    result.peers.graph[inner].edges.children["react"].to_string()
}

#[tokio::test]
async fn keeps_an_instance_of_the_cycle_for_every_provided_version() {
    let result = resolve(
        cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_any_react_peer()),
        &[
            ("a", serde_json::json!({ "outer": "^1.0.0", "react": "17.0.2" })),
            ("b", serde_json::json!({ "outer": "^1.0.0", "react": "18.0.0" })),
        ],
        AutoInstallPeers::Off,
    )
    .await;
    assert_eq!(react_behind_the_cut_edge(&result, "a"), "react@17.0.2");
    assert_eq!(react_behind_the_cut_edge(&result, "b"), "react@18.0.0");
    assert_eq!(
        instances(&result, "outer"),
        ["outer@1.0.0(react@17.0.2)", "outer@1.0.0(react@18.0.0)"],
    );
}

#[tokio::test]
async fn does_not_lend_a_provided_version_to_a_project_without_the_peer() {
    for (with_react, without_react) in [("a", "b"), ("b", "a")] {
        let result = resolve(
            cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_any_react_peer()),
            &[
                (with_react, serde_json::json!({ "outer": "^1.0.0", "react": "17.0.2" })),
                (without_react, serde_json::json!({ "outer": "^1.0.0" })),
            ],
            AutoInstallPeers::Off,
        )
        .await;
        assert_eq!(react_behind_the_cut_edge(&result, with_react), "react@17.0.2");
        let outer = &result.peers.direct_dependencies_by_importer[without_react]["outer"];
        let inner = &result.peers.graph[outer].edges.children["inner"];
        assert_eq!(inner.as_str(), "inner@1.0.0");
        let issues = &result.peers.peer_dependency_issues_by_importer;
        assert!(!issues.contains_key(with_react), "{issues:?}");
        assert_eq!(parent_chains(&issues[without_react]), [["outer", "inner"]]);
    }
}

#[tokio::test]
async fn shares_an_instance_of_the_cycle_between_equal_providers() {
    let project = |entry: &str, react: &str| serde_json::json!({ entry: "^1.0.0", "react": react });
    let result = resolve(
        cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_any_react_peer()),
        &[
            ("a", project("outer", "17.0.2")),
            ("b", project("inner", "18.0.0")),
            ("c", project("wrapper", "17.0.2")),
            ("d", project("outer", "18.0.0")),
        ],
        AutoInstallPeers::Off,
    )
    .await;
    for name in ["outer", "inner"] {
        assert_eq!(
            instances(&result, name),
            [format!("{name}@1.0.0(react@17.0.2)"), format!("{name}@1.0.0(react@18.0.0)")],
        );
    }
    assert_eq!(instances(&result, "wrapper"), ["wrapper@1.0.0(react@17.0.2)"]);
    assert_eq!(react_behind_the_cut_edge(&result, "a"), "react@17.0.2");
    assert_eq!(react_behind_the_cut_edge(&result, "d"), "react@18.0.0");
}

fn renderer_with_react_peer() -> ((String, String), ResolveResult) {
    caret_entry(
        "renderer",
        serde_json::json!({
            "name": "renderer",
            "version": "1.0.0",
            "peerDependencies": { "react": "*" },
        }),
    )
}

#[tokio::test]
async fn keeps_an_instance_of_the_cycle_for_every_peer_of_its_provider() {
    let mut inner = inner_with_any_react_peer();
    inner["peerDependencies"] = serde_json::json!({ "renderer": "*" });
    let mut table = cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner);
    table.extend([renderer_with_react_peer()]);
    let project = |react: &str| serde_json::json!({ "outer": "^1.0.0", "renderer": "^1.0.0", "react": react });
    let result = resolve(
        table,
        &[("a", project("17.0.2")), ("b", project("18.0.0"))],
        AutoInstallPeers::Off,
    )
    .await;
    for (importer, react) in [("a", "react@17.0.2"), ("b", "react@18.0.0")] {
        let outer = &result.peers.direct_dependencies_by_importer[importer]["outer"];
        let inner = &result.peers.graph[outer].edges.children["inner"];
        let renderer = &result.peers.graph[inner].edges.children["renderer"];
        assert_eq!(result.peers.graph[renderer].edges.children["react"].as_str(), react);
    }
}

fn vue(version: &str) -> ((String, String), ResolveResult) {
    let manifest = serde_json::json!({ "name": "vue", "version": version });
    (("vue".to_string(), version.to_string()), fake_result("vue", version, None, manifest))
}

fn tool_with_its_own_react() -> ((String, String), ResolveResult) {
    caret_entry(
        "tool",
        serde_json::json!({
            "name": "tool",
            "version": "1.0.0",
            "dependencies": { "outer": "^1.0.0", "react": "17.0.2" },
        }),
    )
}

#[tokio::test]
async fn binds_the_peer_of_a_package_above_the_cycle() {
    for (with_outer, without_outer) in [("b", "a"), ("a", "b")] {
        let mut table =
            cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_any_react_peer());
        table.extend([tool_with_its_own_react()]);
        let both = serde_json::json!({ "outer": "^1.0.0", "tool": "^1.0.0", "react": "18.0.0" });
        let result = resolve(
            table,
            &[(with_outer, both), (without_outer, serde_json::json!({ "tool": "^1.0.0" }))],
            AutoInstallPeers::Off,
        )
        .await;
        assert_eq!(react_behind_the_cut_edge(&result, with_outer), "react@18.0.0");
        for importer in [with_outer, without_outer] {
            let tool = &result.peers.direct_dependencies_by_importer[importer]["tool"];
            let outer = &result.peers.graph[tool].edges.children["outer"];
            let inner = &result.peers.graph[outer].edges.children["inner"];
            assert_eq!(
                result.peers.graph[inner].edges.children["react"].as_str(),
                "react@17.0.2",
                "importer {importer}",
            );
        }
    }
}

#[tokio::test]
async fn binds_a_peer_provided_next_to_the_cut_edge_in_every_project() {
    for (with_inner, without_inner) in [("b", "a"), ("a", "b")] {
        let result = resolve(
            cycle_table(
                &serde_json::json!({ "inner": "^1.0.0", "react": "^18.0.0" }),
                inner_with_any_react_peer(),
            ),
            &[
                (
                    with_inner,
                    serde_json::json!({ "inner": "^1.0.0", "outer": "^1.0.0", "react": "17.0.2" }),
                ),
                (without_inner, serde_json::json!({ "outer": "^1.0.0" })),
            ],
            AutoInstallPeers::Off,
        )
        .await;
        for importer in [with_inner, without_inner] {
            assert_eq!(
                react_behind_the_cut_edge(&result, importer),
                "react@18.0.0",
                "importer {importer}",
            );
        }
    }
}

#[tokio::test]
async fn reports_a_missing_peer_when_only_an_unused_provider_differs() {
    let mut inner = inner_with_any_react_peer();
    inner["peerDependencies"] = serde_json::json!({ "react": "*", "vue": "*" });
    let mut table = cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner);
    table.extend([tool_with_its_own_react()]);
    let result = resolve(
        table,
        &[
            ("a", serde_json::json!({ "tool": "^1.0.0" })),
            ("b", serde_json::json!({ "tool": "^1.0.0", "react": "18.0.0" })),
        ],
        AutoInstallPeers::Off,
    )
    .await;
    for importer in ["a", "b"] {
        let issues = &result.peers.peer_dependency_issues_by_importer[importer];
        assert_eq!(parent_chains(issues), [["tool", "outer", "inner"]], "importer {importer}");
        assert!(issues.missing.contains_key("vue"), "importer {importer}");
    }
}

fn cycle_with_leaf(
    outer_deps: &serde_json::Value,
    mut inner: serde_json::Value,
) -> HashMap<(String, String), ResolveResult> {
    inner["dependencies"]["leaf"] = "^1.0.0".into();
    let mut table = cycle_table(outer_deps, inner);
    table.extend([caret_entry(
        "leaf",
        serde_json::json!({
            "name": "leaf",
            "version": "1.0.0",
            "peerDependencies": { "react": "^18.0.0" },
        }),
    )]);
    table
}

#[tokio::test]
async fn reports_a_mismatch_once_when_a_cut_target_reuses_the_same_consumer() {
    let table = cycle_with_leaf(
        &serde_json::json!({ "inner": "^1.0.0", "leaf": "^1.0.0" }),
        inner_with_any_react_peer(),
    );
    let project = serde_json::json!({ "outer": "^1.0.0", "react": "17.0.2" });
    let result =
        resolve(table, &[("a", project.clone()), ("b", project)], AutoInstallPeers::Off).await;
    for importer in ["a", "b"] {
        let issues = &result.peers.peer_dependency_issues_by_importer[importer];
        assert_eq!(parent_chains(issues), [["outer", "leaf"]], "importer {importer}");
    }
}

#[tokio::test]
async fn reports_a_bad_peer_version_when_another_peer_differs() {
    let mut inner = inner_with_any_react_peer();
    inner["peerDependencies"] = serde_json::json!({ "vue": "*" });
    let mut table = cycle_with_leaf(&serde_json::json!({ "inner": "^1.0.0" }), inner);
    table.extend([vue("2.0.0"), vue("3.0.0")]);
    let project =
        |vue: &str| serde_json::json!({ "outer": "^1.0.0", "react": "17.0.2", "vue": vue });
    let result =
        resolve(table, &[("a", project("2.0.0")), ("b", project("3.0.0"))], AutoInstallPeers::Off)
            .await;
    for importer in ["a", "b"] {
        let issues = &result.peers.peer_dependency_issues_by_importer[importer];
        assert_eq!(parent_chains(issues), [["outer", "inner", "leaf"]], "importer {importer}");
        assert!(issues.bad.contains_key("react"), "importer {importer}");
    }
}

#[tokio::test]
async fn ignores_a_provider_the_cycle_does_not_see() {
    for react in ["18.0.0", "17.0.2"] {
        let mut table =
            cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_any_react_peer());
        table.extend([tool_with_its_own_react()]);
        let result = resolve(
            table,
            &[
                ("a", serde_json::json!({ "tool": "^1.0.0", "react": "18.0.0" })),
                ("b", serde_json::json!({ "tool": "^1.0.0", "react": react })),
            ],
            AutoInstallPeers::Off,
        )
        .await;
        assert_eq!(instances(&result, "outer"), ["outer@1.0.0"]);
        assert_eq!(instances(&result, "inner"), ["inner@1.0.0(react@17.0.2)"]);
    }
}

#[tokio::test]
async fn does_not_lend_the_peer_of_a_package_above_the_cycle() {
    for (with_tool, with_wrapper) in [("a", "b"), ("b", "a")] {
        let mut table =
            cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_any_react_peer());
        table.extend([tool_with_its_own_react()]);
        let result = resolve(
            table,
            &[
                (with_tool, serde_json::json!({ "tool": "^1.0.0" })),
                (with_wrapper, serde_json::json!({ "wrapper": "^1.0.0" })),
            ],
            AutoInstallPeers::Off,
        )
        .await;
        for (importer, entry, react) in
            [(with_tool, "tool", Some("react@17.0.2")), (with_wrapper, "wrapper", None)]
        {
            let entry = &result.peers.direct_dependencies_by_importer[importer][entry];
            let outer = &result.peers.graph[entry].edges.children["outer"];
            let inner = &result.peers.graph[outer].edges.children["inner"];
            let bound = result.peers.graph[inner].edges.children.get("react");
            assert_eq!(bound.map(DepPath::as_str), react, "importer {importer}");
        }
        let issues = &result.peers.peer_dependency_issues_by_importer;
        assert!(!issues.contains_key(with_tool), "{issues:?}");
        assert_eq!(parent_chains(&issues[with_wrapper]), [["wrapper", "outer", "inner"]]);
    }
}

#[tokio::test]
async fn binds_the_renderer_of_each_project_below_a_package_with_its_own_react() {
    let mut inner = inner_with_any_react_peer();
    inner["peerDependencies"] = serde_json::json!({ "renderer": "*" });
    let mut table = cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner);
    table.extend([tool_with_its_own_react(), renderer_with_react_peer()]);
    let project =
        |react: &str| serde_json::json!({ "tool": "^1.0.0", "renderer": "^1.0.0", "react": react });
    let result = resolve(
        table,
        &[("a", project("17.0.2")), ("b", project("18.0.0"))],
        AutoInstallPeers::Off,
    )
    .await;
    for (importer, react) in [("a", "react@17.0.2"), ("b", "react@18.0.0")] {
        let tool = &result.peers.direct_dependencies_by_importer[importer]["tool"];
        let outer = &result.peers.graph[tool].edges.children["outer"];
        let inner = &result.peers.graph[outer].edges.children["inner"];
        let renderer = &result.peers.graph[inner].edges.children["renderer"];
        assert_eq!(
            result.peers.graph[renderer].edges.children["react"].as_str(),
            react,
            "importer {importer}",
        );
    }
}

#[tokio::test]
async fn reports_a_bad_peer_version_next_to_an_alias_of_the_peer() {
    for alias in ["a-react", "z-react"] {
        let mut table =
            cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner_with_react_peer());
        let react = table[&("react".to_string(), "18.0.0".to_string())].clone();
        table.extend([
            ((alias.to_string(), "npm:react@18.0.0".to_string()), react),
            caret_entry(
                "tool",
                serde_json::json!({
                    "name": "tool",
                    "version": "1.0.0",
                    "dependencies": {
                        "outer": "^1.0.0",
                        "react": "17.0.2",
                        alias: "npm:react@18.0.0",
                    },
                }),
            ),
        ]);
        let result = resolve(
            table,
            &[
                ("a", serde_json::json!({ "tool": "^1.0.0" })),
                ("b", serde_json::json!({ "outer": "^1.0.0", "react": "18.0.0" })),
            ],
            AutoInstallPeers::Off,
        )
        .await;
        let issues = &result.peers.peer_dependency_issues_by_importer;
        assert!(!issues.contains_key("b"), "{issues:?}");
        assert_eq!(parent_chains(&issues["a"]), [["tool", "outer", "inner"]], "alias {alias}");
        assert_eq!(issues["a"].bad["react"][0].found_version, "17.0.2");
    }
}

#[tokio::test]
async fn binds_the_providers_of_each_project_that_are_peers_of_each_other() {
    let package = |name: &str, dependencies: serde_json::Value, peers: serde_json::Value| {
        caret_entry(
            name,
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": dependencies,
                "peerDependencies": peers,
            }),
        )
    };
    let none = || serde_json::json!({});
    let mut table = cycle_table(&none(), inner_with_any_react_peer());
    table.extend([
        package("alpha", none(), serde_json::json!({ "beta": "*", "react": "*" })),
        package("beta", none(), serde_json::json!({ "alpha": "*" })),
        package("outer-1", serde_json::json!({ "inner-1": "^1.0.0" }), none()),
        package(
            "inner-1",
            serde_json::json!({ "outer-1": "^1.0.0" }),
            serde_json::json!({ "alpha": "*" }),
        ),
        package("outer-2", serde_json::json!({ "inner-2": "^1.0.0" }), none()),
        package(
            "inner-2",
            serde_json::json!({ "outer-2": "^1.0.0" }),
            serde_json::json!({ "beta": "*" }),
        ),
    ]);
    let project = |react: &str| {
        serde_json::json!({
            "alpha": "^1.0.0",
            "beta": "^1.0.0",
            "outer-1": "^1.0.0",
            "outer-2": "^1.0.0",
            "react": react,
        })
    };
    let result = resolve(
        table,
        &[("a", project("17.0.2")), ("b", project("18.0.0"))],
        AutoInstallPeers::Off,
    )
    .await;
    for importer in ["a", "b"] {
        let direct = &result.peers.direct_dependencies_by_importer[importer];
        let inner = &result.peers.graph[&direct["outer-2"]].edges.children["inner-2"];
        assert_eq!(
            result.peers.graph[inner].edges.children["beta"], direct["beta"],
            "importer {importer}",
        );
    }
}

#[tokio::test]
async fn binds_the_provider_of_each_project_above_another_occurrence_of_its_peer() {
    let mut inner = inner_with_any_react_peer();
    inner["peerDependencies"] = serde_json::json!({ "plugin": "*", "renderer": "*" });
    let mut table = cycle_table(&serde_json::json!({ "inner": "^1.0.0" }), inner);
    let package = |name: &str, extra: (&str, serde_json::Value)| {
        caret_entry(name, serde_json::json!({ "name": name, "version": "1.0.0", extra.0: extra.1 }))
    };
    let other_renderer = serde_json::json!({ "name": "renderer", "version": "2.0.0" });
    table.extend([
        renderer_with_react_peer(),
        (
            ("renderer".to_string(), "^2.0.0".to_string()),
            fake_result("renderer", "2.0.0", None, other_renderer),
        ),
        package("plugin", ("peerDependencies", serde_json::json!({ "renderer": "*" }))),
        package(
            "tool",
            (
                "dependencies",
                serde_json::json!({ "outer": "^1.0.0", "renderer": "^1.0.0", "react": "17.0.2" }),
            ),
        ),
        package(
            "toolbox",
            ("dependencies", serde_json::json!({ "tool": "^1.0.0", "renderer": "^2.0.0" })),
        ),
    ]);
    let project = |react: &str| {
        serde_json::json!({
            "toolbox": "^1.0.0",
            "plugin": "^1.0.0",
            "renderer": "^1.0.0",
            "react": react,
        })
    };
    let result = resolve(
        table,
        &[("a", project("17.0.2")), ("b", project("18.0.0"))],
        AutoInstallPeers::Off,
    )
    .await;
    for importer in ["a", "b"] {
        let direct = &result.peers.direct_dependencies_by_importer[importer];
        let tool = &result.peers.graph[&direct["toolbox"]].edges.children["tool"];
        let outer = &result.peers.graph[tool].edges.children["outer"];
        let inner = &result.peers.graph[outer].edges.children["inner"];
        assert_eq!(
            result.peers.graph[inner].edges.children["plugin"], direct["plugin"],
            "importer {importer}",
        );
    }
}
