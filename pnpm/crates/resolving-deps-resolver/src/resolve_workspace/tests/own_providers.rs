//! Packages that bring their own copy of a peer provider which the project has
//! too.

use super::{
    RecordingResolver,
    fake_manifest,
    fake_result,
    importer_opts,
    workspace_opts,
};
use crate::resolve_workspace::{
    ResolveWorkspaceResult,
    WorkspaceImporter,
    resolve_workspace,
};
use pnpm_deps_path::DepPath;
use pnpm_package_manifest::DependencyGroup;
use pretty_assertions::assert_eq;
use rustc_hash::FxHashMap as HashMap;
use serde_json::{
    Value,
    json,
};
use std::sync::Mutex;

/// `packages` lists the id, the dependencies, and the peers of each package.
async fn resolve(
    packages: &[(&str, Value, &[&str])],
    projects: &[(&str, Value)],
) -> ResolveWorkspaceResult {
    let mut table = HashMap::default();
    for (id, dependencies, peers) in packages {
        let (name, version) = id.split_once('@').expect("package id");
        let peers: serde_json::Map<String, Value> = peers
            .iter()
            .map(|peer| ((*peer).to_string(), json!("*")))
            .collect();
        let manifest = json!({
            "name": name,
            "version": version,
            "dependencies": dependencies,
            "peerDependencies": peers,
        });
        table.insert(
            (name.to_string(), version.to_string()),
            fake_result(name, version, None, manifest),
        );
    }
    let resolver = RecordingResolver { table, seen: Mutex::new(HashMap::default()) };
    let manifests: Vec<_> = projects
        .iter()
        .map(|(id, dependencies)| ((*id).to_string(), fake_manifest(dependencies.clone())))
        .collect();
    let importers: Vec<_> = manifests
        .iter()
        .map(|(id, (_, manifest))| WorkspaceImporter { id: id.clone(), manifest })
        .collect();
    let opts = workspace_opts(false, false);
    resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |importer| {
        importer_opts(std::path::PathBuf::from("/repo").join(&importer.id), None)
    })
    .await
    .expect("resolve workspace")
}

/// The instance at the end of `path`, which starts at a project.
fn instance_at<'a>(result: &'a ResolveWorkspaceResult, path: &[&str]) -> &'a DepPath {
    let [project, direct, rest @ ..] = path else { panic!("path without a dependency") };
    let mut instance = &result.peers.direct_dependencies_by_importer[*project][*direct];
    for alias in rest {
        instance = &result.peers.graph[instance].edges.children[*alias];
    }
    instance
}

#[tokio::test]
async fn binds_the_own_provider_whose_peer_differs() {
    let result = resolve(
        &[
            ("core@1.0.0", json!({}), &[]),
            ("core@2.0.0", json!({}), &[]),
            ("core@3.0.0", json!({}), &[]),
            ("plugin@2.0.0", json!({}), &["core"]),
            ("lib@1.0.0", json!({}), &["plugin"]),
            ("tool@1.0.0", json!({ "core": "1.0.0", "lib": "1.0.0", "plugin": "2.0.0" }), &[]),
            ("wrapper@1.0.0", json!({ "tool": "1.0.0" }), &[]),
        ],
        &[
            ("a", json!({ "core": "2.0.0", "plugin": "2.0.0", "tool": "1.0.0" })),
            ("b", json!({ "core": "3.0.0", "plugin": "2.0.0", "wrapper": "1.0.0" })),
        ],
    )
    .await;

    for path in [&["a", "tool", "lib", "plugin"][..], &["b", "wrapper", "tool", "lib", "plugin"]] {
        assert_eq!(instance_at(&result, path).as_str(), "plugin@2.0.0(core@1.0.0)", "{path:?}");
    }
}

#[tokio::test]
async fn binds_the_own_provider_whose_dependency_takes_a_differing_peer() {
    let result = resolve(
        &[
            ("core@1.0.0", json!({}), &[]),
            ("core@2.0.0", json!({}), &[]),
            ("helper@1.0.0", json!({}), &["core"]),
            ("plugin@1.0.0", json!({ "helper": "1.0.0" }), &[]),
            ("lib@1.0.0", json!({}), &["plugin"]),
            ("tool@1.0.0", json!({ "core": "1.0.0", "lib": "1.0.0", "plugin": "1.0.0" }), &[]),
        ],
        &[("a", json!({ "core": "2.0.0", "plugin": "1.0.0", "tool": "1.0.0" }))],
    )
    .await;

    assert_eq!(
        instance_at(&result, &["a", "tool", "lib", "plugin"]).as_str(),
        "plugin@1.0.0(core@1.0.0)",
    );
}

/// `bundler` differs because `core` does, and `plugin` differs only because
/// `bundler` does.
#[tokio::test]
async fn binds_the_own_provider_whose_provider_differs() {
    let result = resolve(
        &[
            ("core@1.0.0", json!({}), &[]),
            ("core@2.0.0", json!({}), &[]),
            ("bundler@1.0.0", json!({}), &["core"]),
            ("plugin@1.0.0", json!({}), &["bundler"]),
            ("lib@1.0.0", json!({}), &["plugin"]),
            (
                "tool@1.0.0",
                json!({
                    "bundler": "1.0.0",
                    "core": "1.0.0",
                    "lib": "1.0.0",
                    "plugin": "1.0.0",
                }),
                &[],
            ),
        ],
        &[(
            "a",
            json!({ "bundler": "1.0.0", "core": "2.0.0", "plugin": "1.0.0", "tool": "1.0.0" }),
        )],
    )
    .await;

    assert_eq!(
        instance_at(&result, &["a", "tool", "lib", "plugin"]).as_str(),
        "plugin@1.0.0(bundler@1.0.0(core@1.0.0))",
    );
}

/// `tool` provides `plugin`, but the `bundler` that `plugin` takes comes from
/// the project, and so does the `core` of that `bundler`.
#[tokio::test]
async fn keeps_cycles_apart_by_the_providers_of_an_inherited_provider() {
    let result = resolve(
        &[
            ("core@1.0.0", json!({}), &[]),
            ("core@3.0.0", json!({}), &[]),
            ("bundler@1.0.0", json!({}), &["core"]),
            ("plugin@2.0.0", json!({}), &["bundler"]),
            ("plugin@3.0.0", json!({}), &[]),
            ("alpha@1.0.0", json!({ "gamma": "1.0.0" }), &["plugin"]),
            ("beta@1.0.0", json!({ "alpha": "1.0.0" }), &[]),
            ("gamma@1.0.0", json!({ "beta": "1.0.0" }), &[]),
            ("tool@1.0.0", json!({ "core": "1.0.0", "gamma": "1.0.0", "plugin": "2.0.0" }), &[]),
        ],
        &[
            (
                "a",
                json!({
                    "alpha": "1.0.0",
                    "bundler": "1.0.0",
                    "core": "1.0.0",
                    "plugin": "2.0.0",
                }),
            ),
            (
                "b",
                json!({
                    "bundler": "1.0.0",
                    "core": "3.0.0",
                    "plugin": "3.0.0",
                    "tool": "1.0.0",
                }),
            ),
        ],
    )
    .await;

    for path in [
        &["a", "alpha", "plugin", "bundler", "core"][..],
        &["b", "tool", "gamma", "beta", "alpha", "plugin", "bundler", "core"],
    ] {
        let expected = if path[0] == "a" { "core@1.0.0" } else { "core@3.0.0" };
        assert_eq!(instance_at(&result, path).as_str(), expected, "{path:?}");
    }
}

/// Every pass around the cycle nests `plugin` and `bundler` one level deeper
/// into each other.
#[tokio::test]
async fn ends_a_cycle_that_nests_providers_that_are_peers_of_each_other() {
    let result = resolve(
        &[
            ("bundler@1.0.0", json!({}), &[]),
            ("bundler@3.0.0", json!({}), &["plugin"]),
            ("plugin@2.0.0", json!({}), &["bundler"]),
            ("plugin@3.0.0", json!({}), &[]),
            ("alpha@1.0.0", json!({ "beta": "1.0.0", "plugin": "2.0.0" }), &[]),
            ("beta@1.0.0", json!({ "gamma": "1.0.0" }), &[]),
            ("gamma@1.0.0", json!({ "alpha": "1.0.0", "bundler": "3.0.0" }), &[]),
            ("tool@1.0.0", json!({ "gamma": "1.0.0" }), &[]),
        ],
        &[
            ("a", json!({ "bundler": "1.0.0", "plugin": "2.0.0", "tool": "1.0.0" })),
            ("b", json!({ "bundler": "1.0.0", "plugin": "3.0.0", "tool": "1.0.0" })),
        ],
    )
    .await;

    assert!(result.peers.graph.contains_key(instance_at(&result, &["b", "tool", "gamma"])));
}

const LAYERS: usize = 20;
const WIDTH: usize = 3;
const PROVIDERS: [&str; 4] = ["p0", "p1", "p2", "p3"];

/// A package that depends on the whole next layer. It brings its own copies of
/// some of the [`PROVIDERS`] and has the others as peers.
fn layer_package(layer: usize, column: usize) -> (String, Value, Vec<&'static str>) {
    let next_layer = (0..WIDTH)
        .filter(|_| layer + 1 < LAYERS)
        .map(|next| format!("n{}-{next}", layer + 1));
    let is_own = |index: usize| (layer + column + index) % 5 < 3;
    let (own, peers): (Vec<_>, Vec<_>) = (0..PROVIDERS.len()).partition(|&index| is_own(index));
    let dependencies: serde_json::Map<String, Value> = own
        .into_iter()
        .map(|index| PROVIDERS[index].to_string())
        .chain(next_layer)
        .map(|name| (name, json!("1.0.0")))
        .collect();
    let peers = peers
        .into_iter()
        .map(|index| PROVIDERS[index])
        .collect();
    (format!("n{layer}-{column}@1.0.0"), dependencies.into(), peers)
}

/// Walking a layer again for every copy of a provider takes exponential time.
#[tokio::test]
async fn shares_copies_of_providers_that_are_peers_of_each_other() {
    let providers = PROVIDERS.map(|provider| {
        let peers = PROVIDERS
            .into_iter()
            .filter(|peer| *peer != provider)
            .collect();
        (format!("{provider}@1.0.0"), json!({}), peers)
    });
    let layers = (0..LAYERS * WIDTH).map(|index| layer_package(index / WIDTH, index % WIDTH));
    let packages: Vec<_> = providers
        .into_iter()
        .chain(layers)
        .collect();
    let packages: Vec<_> = packages
        .iter()
        .map(|(id, dependencies, peers)| (id.as_str(), dependencies.clone(), &peers[..]))
        .collect();
    let project = json!({
        "n0-0": "1.0.0",
        "p0": "1.0.0",
        "p1": "1.0.0",
        "p2": "1.0.0",
        "p3": "1.0.0",
    });

    let result = resolve(&packages, &[("a", project)]).await;

    assert_eq!(result.peers.graph.len(), PROVIDERS.len() + 1 + (LAYERS - 1) * WIDTH);
}
