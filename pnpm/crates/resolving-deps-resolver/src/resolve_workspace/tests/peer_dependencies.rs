use super::{
    super::{
        WorkspaceImporter,
        resolve_workspace,
    },
    ManifestAvailability,
    RecordingResolver,
    WarmupProbeResolver,
    announced_finalized_packages,
    caret_entry,
    deps,
    fake_manifest,
    fake_result,
    importer_opts,
    link_root_dep_peer_provider,
    lockfile_fixtures::graph_versions_of,
    resolve_single_importer,
    resolve_with_transient_shared_walk,
    table_entry,
    workspace_opts,
};
use crate::PeerDependentsDedupe;
use pnpm_lockfile::{
    DirectoryResolution,
    LockfileResolution,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_resolving_resolver_base::PkgResolutionId;
use pretty_assertions::assert_eq;
use rustc_hash::FxHashMap as HashMap;
use std::{
    collections::BTreeMap,
    sync::Mutex,
};

#[tokio::test]
async fn workspace_root_direct_deps_resolve_child_importer_peers() {
    let (_root_tmp, root_manifest) = fake_manifest(serde_json::json!({
        "typescript": "~5.9.3",
    }));
    let (_app_tmp, app_manifest) = fake_manifest(serde_json::json!({
        "rollup": "^4.0.0",
        "plugin": "^1.0.0",
    }));
    let mut table = HashMap::default();
    table.insert(
        ("typescript".to_string(), "~5.9.3".to_string()),
        fake_result(
            "typescript",
            "5.9.3",
            None,
            serde_json::json!({ "name": "typescript", "version": "5.9.3" }),
        ),
    );
    table.insert(
        ("typescript".to_string(), "5.9.3".to_string()),
        fake_result(
            "typescript",
            "5.9.3",
            None,
            serde_json::json!({ "name": "typescript", "version": "5.9.3" }),
        ),
    );
    table.insert(
        ("rollup".to_string(), "^4.0.0".to_string()),
        fake_result(
            "rollup",
            "4.0.0",
            None,
            serde_json::json!({ "name": "rollup", "version": "4.0.0" }),
        ),
    );
    table.insert(
        ("plugin".to_string(), "^1.0.0".to_string()),
        fake_result(
            "plugin",
            "1.0.0",
            None,
            serde_json::json!({
                "name": "plugin",
                "version": "1.0.0",
                "peerDependencies": {
                    "rollup": "^4.0.0",
                    "typescript": "^5.0.0"
                }
            }),
        ),
    );
    let resolver = RecordingResolver { table, seen: Mutex::new(HashMap::default()) };
    let importers = vec![
        WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest },
        WorkspaceImporter { id: "packages/app".to_string(), manifest: &app_manifest },
    ];
    let mut opts = workspace_opts(false, false);
    opts.peers.resolve_peers_from_workspace_root = true;

    let result =
        resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |importer| {
            let project_dir = match importer.id.as_str() {
                "." => std::path::PathBuf::from("/repo"),
                "packages/app" => std::path::PathBuf::from("/repo/packages/app"),
                _ => unreachable!("unexpected importer"),
            };
            importer_opts(project_dir, None)
        })
        .await
        .expect("resolve workspace");

    assert_eq!(
        result.peers.direct_dependencies_by_importer["packages/app"]["plugin"].as_str(),
        "plugin@1.0.0(rollup@4.0.0)(typescript@5.9.3)",
    );
}

#[tokio::test]
async fn local_workspace_package_version_can_satisfy_another_importers_optional_peer() {
    let mut table = HashMap::default();
    table.insert(
        ("needs-opt".to_string(), "1.0.0".to_string()),
        fake_result(
            "needs-opt",
            "1.0.0",
            None,
            serde_json::json!({
                "name": "needs-opt",
                "version": "1.0.0",
                "peerDependencies": { "opt": "^1.0.0" },
                "peerDependenciesMeta": { "opt": { "optional": true } },
            }),
        ),
    );
    let mut local_opt =
        fake_result("opt", "1.0.0", None, serde_json::json!({ "name": "opt", "version": "1.0.0" }));
    local_opt.id = PkgResolutionId::from("link:packages/opt".to_string());
    local_opt.package.name_ver = None;
    local_opt.resolution = LockfileResolution::Directory(DirectoryResolution {
        directory: "packages/opt".to_string(),
    });
    local_opt.resolved_via = "local-filesystem".to_string();
    table.insert(("opt".to_string(), "workspace:*".to_string()), local_opt);
    table.insert(
        ("opt".to_string(), "1.0.0".to_string()),
        fake_result("opt", "1.0.0", None, serde_json::json!({ "name": "opt", "version": "1.0.0" })),
    );
    let resolver = RecordingResolver { table, seen: Mutex::new(HashMap::default()) };
    let (tmp_root, root_manifest) = fake_manifest(serde_json::json!({ "opt": "workspace:*" }));
    let (tmp_a, a_manifest) = fake_manifest(serde_json::json!({ "needs-opt": "1.0.0" }));
    let importers = [
        WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest },
        WorkspaceImporter { id: "pkg-a".to_string(), manifest: &a_manifest },
    ];
    let dirs = [tmp_root.path(), tmp_a.path()];

    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    opts.peers.dedupe_peer_dependents = PeerDependentsDedupe::On;
    let mut next = 0;
    let result = resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |_| {
        let dir = dirs[next].to_path_buf();
        next += 1;
        let mut opts = importer_opts(dir, None);
        opts.peers.auto_install_peers = true;
        opts
    })
    .await
    .unwrap();

    let direct = result.peers.direct_dependencies_by_importer.get("pkg-a").expect("pkg-a");
    assert_eq!(
        direct.get("needs-opt").map(std::string::ToString::to_string),
        Some("needs-opt@1.0.0(opt@1.0.0)".to_string()),
    );
    assert_eq!(
        direct.get("opt").map(std::string::ToString::to_string),
        Some("opt@1.0.0".to_string()),
    );
}

/// `needs-opt` has an optional peer `opt`. `provider` depends on `opt`,
/// and `workspace-carrier` depends on it through `workspace:*`.
fn optional_peer_table() -> HashMap<(String, String), pnpm_resolving_resolver_base::ResolveResult> {
    let mut table = HashMap::default();
    table.insert(
        ("needs-opt".to_string(), "1.0.0".to_string()),
        fake_result(
            "needs-opt",
            "1.0.0",
            None,
            serde_json::json!({
                "name": "needs-opt",
                "version": "1.0.0",
                "peerDependencies": { "opt": "^1.0.0" },
                "peerDependenciesMeta": { "opt": { "optional": true } },
            }),
        ),
    );
    table.insert(
        ("provider".to_string(), "1.0.0".to_string()),
        fake_result(
            "provider",
            "1.0.0",
            None,
            serde_json::json!({ "name": "provider", "version": "1.0.0", "dependencies": { "opt": "1.0.0" } }),
        ),
    );
    table.insert(
        ("workspace-carrier".to_string(), "1.0.0".to_string()),
        fake_result(
            "workspace-carrier",
            "1.0.0",
            None,
            serde_json::json!({
                "name": "workspace-carrier",
                "version": "1.0.0",
                "dependencies": { "opt": "workspace:*" },
            }),
        ),
    );
    table.insert(
        ("opt".to_string(), "1.0.0".to_string()),
        fake_result("opt", "1.0.0", None, serde_json::json!({ "name": "opt", "version": "1.0.0" })),
    );
    let mut local_opt =
        fake_result("opt", "1.0.0", None, serde_json::json!({ "name": "opt", "version": "1.0.0" }));
    local_opt.id = PkgResolutionId::from("link:packages/opt".to_string());
    local_opt.package.name_ver = None;
    local_opt.resolution = LockfileResolution::Directory(DirectoryResolution {
        directory: "packages/opt".to_string(),
    });
    local_opt.resolved_via = "local-filesystem".to_string();
    table.insert(("opt".to_string(), "workspace:*".to_string()), local_opt);
    table
}

/// `pkg-b` depends on `opt`. Returns how `pkg-a`'s `needs-opt` resolved.
async fn resolve_optional_peer_of_pkg_a(
    pkg_a_deps: serde_json::Value,
    dedupe: PeerDependentsDedupe,
) -> String {
    resolve_optional_peer_of_pkg_a_beside(pkg_a_deps, serde_json::json!({ "opt": "1.0.0" }), dedupe)
        .await
}

async fn resolve_optional_peer_of_pkg_a_beside(
    pkg_a_deps: serde_json::Value,
    pkg_b_deps: serde_json::Value,
    dedupe: PeerDependentsDedupe,
) -> String {
    let resolver =
        RecordingResolver { table: optional_peer_table(), seen: Mutex::new(HashMap::default()) };
    let (tmp_root, root_manifest) = fake_manifest(serde_json::json!({}));
    let (tmp_a, a_manifest) = fake_manifest(pkg_a_deps);
    let (tmp_b, b_manifest) = fake_manifest(pkg_b_deps);
    let importers = [
        WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest },
        WorkspaceImporter { id: "pkg-a".to_string(), manifest: &a_manifest },
        WorkspaceImporter { id: "pkg-b".to_string(), manifest: &b_manifest },
    ];
    let dirs = [tmp_root.path(), tmp_a.path(), tmp_b.path()];

    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    opts.peers.dedupe_peer_dependents = dedupe;
    let mut next = 0;
    let result = resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |_| {
        let dir = dirs[next].to_path_buf();
        next += 1;
        importer_opts(dir, None)
    })
    .await
    .unwrap();

    result.peers.direct_dependencies_by_importer["pkg-a"]["needs-opt"].to_string()
}

/// <https://github.com/orgs/pnpm/discussions/16666>
#[tokio::test]
async fn without_dedupe_peer_dependents_another_importers_version_does_not_supply_an_optional_peer()
{
    let resolved = resolve_optional_peer_of_pkg_a(
        serde_json::json!({ "needs-opt": "1.0.0" }),
        PeerDependentsDedupe::Off,
    )
    .await;
    assert_eq!(resolved, "needs-opt@1.0.0");
}

#[tokio::test]
async fn with_dedupe_peer_dependents_another_importers_version_supplies_an_optional_peer() {
    let resolved = resolve_optional_peer_of_pkg_a(
        serde_json::json!({ "needs-opt": "1.0.0" }),
        PeerDependentsDedupe::On,
    )
    .await;
    assert_eq!(resolved, "needs-opt@1.0.0(opt@1.0.0)");
}

#[tokio::test]
async fn without_dedupe_peer_dependents_the_importers_own_dependencies_supply_an_optional_peer() {
    let resolved = resolve_optional_peer_of_pkg_a(
        serde_json::json!({ "needs-opt": "1.0.0", "provider": "1.0.0" }),
        PeerDependentsDedupe::Off,
    )
    .await;
    assert_eq!(resolved, "needs-opt@1.0.0(opt@1.0.0)");
}

#[tokio::test]
async fn project_scoped_optional_peers_keep_another_importers_version_from_supplying_an_optional_peer()
 {
    let resolved = resolve_optional_peer_of_pkg_a(
        serde_json::json!({ "needs-opt": "1.0.0" }),
        PeerDependentsDedupe::OnWithProjectScopedOptionalPeers,
    )
    .await;
    assert_eq!(resolved, "needs-opt@1.0.0");
}

/// `pkg-b` resolves `needs-opt` with the peer, and deduplication must not
/// hand that variant to `pkg-a`.
#[tokio::test]
async fn project_scoped_optional_peers_survive_peer_dependents_deduplication() {
    let resolved = resolve_optional_peer_of_pkg_a_beside(
        serde_json::json!({ "needs-opt": "1.0.0" }),
        serde_json::json!({ "needs-opt": "1.0.0", "opt": "1.0.0" }),
        PeerDependentsDedupe::OnWithProjectScopedOptionalPeers,
    )
    .await;
    assert_eq!(resolved, "needs-opt@1.0.0");
}

#[tokio::test]
async fn project_scoped_optional_peers_let_the_importers_own_dependencies_supply_an_optional_peer()
{
    let resolved = resolve_optional_peer_of_pkg_a(
        serde_json::json!({ "needs-opt": "1.0.0", "provider": "1.0.0" }),
        PeerDependentsDedupe::OnWithProjectScopedOptionalPeers,
    )
    .await;
    assert_eq!(resolved, "needs-opt@1.0.0(opt@1.0.0)");
}

/// A workspace package resolved without a registry `name_ver` still
/// counts as part of the importer's own dependencies.
#[tokio::test]
async fn without_dedupe_peer_dependents_a_workspace_package_in_the_importers_own_dependencies_supplies_an_optional_peer()
 {
    let resolved = resolve_optional_peer_of_pkg_a(
        serde_json::json!({ "needs-opt": "1.0.0", "workspace-carrier": "1.0.0" }),
        PeerDependentsDedupe::Off,
    )
    .await;
    assert!(resolved.starts_with("needs-opt@1.0.0(opt@"), "{resolved}");
}

/// The pin satisfies `host`'s optional peer range and the owner's
/// pick does not, so this picker installs nothing only if unreachable
/// candidates are filtered out.
#[tokio::test]
async fn transiently_walked_subtree_versions_do_not_bias_optional_peer_hoists() {
    let host_manifest = serde_json::json!({
        "name": "host",
        "version": "1.0.0",
        "peerDependencies": { "dep": "^1.0.0" },
        "peerDependenciesMeta": { "dep": { "optional": true } },
    });
    let result = resolve_with_transient_shared_walk(
        host_manifest,
        "1.0.0",
        &[("^1.0.0", "2.0.0"), ("1.0.0", "1.0.0")],
    )
    .await;

    let direct = result.peers.direct_dependencies_by_importer.get(".").expect("root importer");
    assert_eq!(
        direct.get("host").map(std::string::ToString::to_string),
        Some("host@1.0.0".to_string()),
        "the unreachable dep@1.0.0 must not satisfy host's optional peer",
    );
    assert_eq!(direct.get("dep"), None, "no optional-peer hoist may install dep");
    assert_eq!(graph_versions_of(&result, "dep"), ["2.0.0"]);
}

/// The required-peer picker dedupes onto the highest satisfying
/// candidate, so the pin is higher than (and as satisfying as) the
/// owner's pick, the arrangement where unreachable-candidate
/// filtering is observable through this picker.
#[tokio::test]
async fn transiently_walked_subtree_versions_do_not_bias_required_peer_hoists() {
    let host_manifest = serde_json::json!({
        "name": "host",
        "version": "1.0.0",
        "peerDependencies": { "dep": "^1.0.0" },
    });
    let result = resolve_with_transient_shared_walk(
        host_manifest,
        "1.9.0",
        &[("^1.0.0", "1.5.0"), ("1.5.0", "1.5.0"), ("1.9.0", "1.9.0")],
    )
    .await;

    let direct = result.peers.direct_dependencies_by_importer.get(".").expect("root importer");
    assert_eq!(
        direct.get("host").map(std::string::ToString::to_string),
        Some("host@1.0.0(dep@1.5.0)".to_string()),
        "the required-peer hoist must dedupe onto the reachable version",
    );
    assert_eq!(
        direct.get("dep").map(std::string::ToString::to_string),
        Some("dep@1.5.0".to_string()),
    );
    assert_eq!(graph_versions_of(&result, "dep"), ["1.5.0"]);
}

/// The root's `react` wins even though it doesn't satisfy `lucide-react`'s
/// declared peer range: keeping one copy across the workspace is the point
/// of the setting.
#[tokio::test]
async fn non_root_importer_hoists_the_root_importers_peer_provider() {
    let (_root_tmp, root_manifest) = fake_manifest(serde_json::json!({ "react": "19.2.0" }));
    let (_app_tmp, app_manifest) = fake_manifest(serde_json::json!({ "lucide": "1.0.0" }));
    let importers = vec![
        WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest },
        WorkspaceImporter { id: "app-b".to_string(), manifest: &app_manifest },
    ];
    let resolver = RecordingResolver {
        table: HashMap::from_iter([
            (
                ("react".to_string(), "19.2.0".to_string()),
                fake_result(
                    "react",
                    "19.2.0",
                    None,
                    serde_json::json!({ "name": "react", "version": "19.2.0" }),
                ),
            ),
            (
                ("react".to_string(), "^18.0.0".to_string()),
                fake_result(
                    "react",
                    "18.3.1",
                    None,
                    serde_json::json!({ "name": "react", "version": "18.3.1" }),
                ),
            ),
            (
                ("lucide".to_string(), "1.0.0".to_string()),
                fake_result(
                    "lucide",
                    "1.0.0",
                    None,
                    serde_json::json!({
                        "name": "lucide",
                        "version": "1.0.0",
                        "peerDependencies": { "react": "^18.0.0" },
                    }),
                ),
            ),
        ]),
        seen: Mutex::new(HashMap::default()),
    };
    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    opts.peers.resolve_peers_from_workspace_root = true;
    let result =
        resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |importer| {
            let mut importer_opts =
                importer_opts(std::path::PathBuf::from("/repo").join(&importer.id), None);
            importer_opts.peers.resolve_peers_from_workspace_root = true;
            importer_opts
        })
        .await
        .expect("resolve workspace with a root-provided peer");

    assert_eq!(graph_versions_of(&result, "react"), ["19.2.0"], "one react, the root's");
    let app_deps = &result.peers.direct_dependencies_by_importer["app-b"];
    assert_eq!(app_deps["react"].as_str(), "react@19.2.0");
    assert_eq!(app_deps["lucide"].as_str(), "lucide@1.0.0(react@19.2.0)");
}

/// A tarball / git / local root dep leaves `name_ver` unset, and the alias
/// it was declared under need not be its name.
#[tokio::test]
async fn root_dep_named_only_by_its_manifest_still_provides_the_peer() {
    const TARBALL: &str = "https://tarballs.example/real-peer-1.0.0.tgz";
    let (_root_tmp, root_manifest) = fake_manifest(serde_json::json!({ "aliased": TARBALL }));
    let (_app_tmp, app_manifest) = fake_manifest(serde_json::json!({ "consumer": "1.0.0" }));
    let importers = vec![
        WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest },
        WorkspaceImporter { id: "app-b".to_string(), manifest: &app_manifest },
    ];
    let mut unnamed = fake_result(
        "real-peer",
        "1.0.0",
        None,
        serde_json::json!({ "name": "real-peer", "version": "1.0.0" }),
    );
    unnamed.package.name_ver = None;
    unnamed.id = pnpm_resolving_resolver_base::PkgResolutionId::from(TARBALL.to_string());
    unnamed.alias = Some("aliased".to_string());
    let resolver = RecordingResolver {
        table: HashMap::from_iter([
            (("aliased".to_string(), TARBALL.to_string()), unnamed.clone()),
            (("real-peer".to_string(), TARBALL.to_string()), unnamed),
            (
                ("real-peer".to_string(), "^1.0.0".to_string()),
                fake_result(
                    "real-peer",
                    "1.9.9",
                    None,
                    serde_json::json!({ "name": "real-peer", "version": "1.9.9" }),
                ),
            ),
            (
                ("consumer".to_string(), "1.0.0".to_string()),
                fake_result(
                    "consumer",
                    "1.0.0",
                    None,
                    serde_json::json!({
                        "name": "consumer",
                        "version": "1.0.0",
                        "peerDependencies": { "real-peer": "^1.0.0" },
                    }),
                ),
            ),
        ]),
        seen: Mutex::new(HashMap::default()),
    };
    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    opts.peers.resolve_peers_from_workspace_root = true;
    let result =
        resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |importer| {
            let mut importer_opts =
                importer_opts(std::path::PathBuf::from("/repo").join(&importer.id), None);
            importer_opts.peers.resolve_peers_from_workspace_root = true;
            importer_opts
        })
        .await
        .expect("resolve workspace with a manifest-named root peer provider");

    assert!(
        !result.peers.graph
            .keys()
            .map(crate::DepPath::as_str)
            .any(|text| text.contains("1.9.9")),
        "the peer must come from the root's tarball dep, not a second copy off the registry: {:?}",
        result.peers.graph
            .keys()
            .map(crate::DepPath::as_str)
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>(),
    );
}

/// A `file:` tarball has no directory to read a version out of, so the
/// root's specifier reaches no candidate at all. Both shapes a local
/// resolution can take are covered: with a manifest the dep is nameable
/// and carries the resolver's own specifier, without one it is named by
/// its alias from the declared specifier.
#[tokio::test]
async fn a_project_relative_root_dep_is_not_offered_as_a_peer_provider() {
    project_relative_root_dep_is_not_a_provider(
        "file:./vendor/real-peer.tgz",
        ManifestAvailability::Absent,
    )
    .await;
}

#[tokio::test]
async fn a_nameable_project_relative_root_dep_is_not_offered_as_a_peer_provider() {
    project_relative_root_dep_is_not_a_provider(
        "file:./vendor/real-peer.tgz",
        ManifestAvailability::Present,
    )
    .await;
}

/// The path form of `workspace:` names a directory relative to the
/// declaring project, so it goes through the same manifest read as
/// `link:` and `file:`, unlike the range form, which
/// [`fn@a_workspace_range_root_dep_is_offered_as_a_peer_provider`] covers.
/// Nothing is on disk at the path here, so it yields no candidate.
#[tokio::test]
async fn a_workspace_path_root_dep_is_not_offered_as_a_peer_provider() {
    project_relative_root_dep_is_not_a_provider(
        "workspace:../packages/real-peer",
        ManifestAvailability::Present,
    )
    .await;
}

/// The root's authority over the peer does not depend on the protocol it
/// declared the package with: the linked package's own version stands in
/// for its path, so a sibling's newer copy loses to it exactly as it would
/// to a registry dependency of the root.
#[tokio::test]
async fn a_link_root_dep_provides_the_peer_at_the_linked_packages_version() {
    link_root_dep_peer_provider("package.json", Some("1.2.3"), "real-peer@1.2.3").await;
}

#[tokio::test]
async fn a_link_root_dep_with_a_yaml_or_json5_manifest_provides_the_peer() {
    for basename in ["package.yaml", "package.json5"] {
        link_root_dep_peer_provider(basename, Some("1.2.3"), "real-peer@1.2.3").await;
    }
}

/// Nothing stands in for the path when the target names no version, so the
/// root offers no candidate and the peer falls through to the graph, the
/// path itself must never survive as the specifier.
#[tokio::test]
async fn a_versionless_link_root_dep_is_not_offered_as_a_peer_provider() {
    link_root_dep_peer_provider("package.json", None, "real-peer@1.9.9").await;
}

/// A `workspace:` range selects the same workspace package from every
/// importer, so the root's copy satisfies another importer's peer instead
/// of a second copy off the registry.
#[tokio::test]
async fn a_workspace_range_root_dep_is_offered_as_a_peer_provider() {
    const WORKSPACE_RANGE: &str = "workspace:^1.0.0";
    const LINK: &str = "link:../packages/real-peer";
    let (_root_tmp, root_manifest) =
        fake_manifest(serde_json::json!({ "real-peer": WORKSPACE_RANGE }));
    let (_app_tmp, app_manifest) = fake_manifest(serde_json::json!({ "consumer": "1.0.0" }));
    let importers = vec![
        WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest },
        WorkspaceImporter { id: "app-b".to_string(), manifest: &app_manifest },
    ];
    let mut linked = fake_result(
        "real-peer",
        "1.0.0",
        None,
        serde_json::json!({ "name": "real-peer", "version": "1.0.0" }),
    );
    linked.package.name_ver = None;
    linked.normalized_bare_specifier = Some(WORKSPACE_RANGE.to_string());
    linked.id = pnpm_resolving_resolver_base::PkgResolutionId::from(LINK.to_string());
    linked.resolution = LockfileResolution::Directory(DirectoryResolution {
        directory: "../packages/real-peer".to_string(),
    });
    linked.resolved_via = "workspace".to_string();
    let resolver = RecordingResolver {
        table: HashMap::from_iter([
            (("real-peer".to_string(), WORKSPACE_RANGE.to_string()), linked),
            (
                ("real-peer".to_string(), "^1.0.0".to_string()),
                fake_result(
                    "real-peer",
                    "1.9.9",
                    None,
                    serde_json::json!({ "name": "real-peer", "version": "1.9.9" }),
                ),
            ),
            (
                ("consumer".to_string(), "1.0.0".to_string()),
                fake_result(
                    "consumer",
                    "1.0.0",
                    None,
                    serde_json::json!({
                        "name": "consumer",
                        "version": "1.0.0",
                        "peerDependencies": { "real-peer": "^1.0.0" },
                    }),
                ),
            ),
        ]),
        seen: Mutex::new(HashMap::default()),
    };
    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    opts.peers.resolve_peers_from_workspace_root = true;
    let result =
        resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |importer| {
            let mut importer_opts =
                importer_opts(std::path::PathBuf::from("/repo").join(&importer.id), None);
            importer_opts.peers.resolve_peers_from_workspace_root = true;
            importer_opts
        })
        .await
        .expect("resolve workspace with a workspace: range root dep");

    assert_eq!(result.peers.direct_dependencies_by_importer["."]["real-peer"].as_str(), LINK);
    assert_eq!(
        result.peers.direct_dependencies_by_importer["app-b"]["real-peer"].as_str(),
        "link:../../packages/real-peer",
        "app-b's peer is the same workspace package, reached from app-b's own directory",
    );
    assert!(
        !result.peers.graph
            .keys()
            .map(crate::DepPath::as_str)
            .any(|text| text.contains("1.9.9")),
        "no second copy off the registry: {:?}",
        result.peers.graph
            .keys()
            .map(crate::DepPath::as_str)
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>(),
    );
}

/// End-to-end companion of
/// `resolve_peers::tests::cached_subtree_reuse_reports_no_peer_providers`:
/// pkg-b reuses two foreign-owned subtrees, `mid`, whose walk resolved
/// `peerpkg`, and `s2wrap`, whose consumer's miss the owning importer
/// satisfied from its own ancestors (hiding it from pkg-b's hoist).
#[tokio::test]
async fn importer_sharing_foreign_subtrees_binds_peers_from_workspace_root() {
    let mut table = HashMap::default();
    table.insert(
        ("mid".to_string(), "1.0.0".to_string()),
        fake_result(
            "mid",
            "1.0.0",
            None,
            serde_json::json!({
                "name": "mid",
                "version": "1.0.0",
                "dependencies": { "peerpkg": "2.0.0", "consumer": "1.0.0" },
            }),
        ),
    );
    table.insert(
        ("consumer".to_string(), "1.0.0".to_string()),
        fake_result(
            "consumer",
            "1.0.0",
            None,
            serde_json::json!({
                "name": "consumer",
                "version": "1.0.0",
                "peerDependencies": { "peerpkg": "*", "peerx": "*" },
            }),
        ),
    );
    table.insert(
        ("holder".to_string(), "1.0.0".to_string()),
        fake_result(
            "holder",
            "1.0.0",
            None,
            serde_json::json!({
                "name": "holder",
                "version": "1.0.0",
                "dependencies": { "peerpkg": "2.0.0", "s2wrap": "1.0.0" },
            }),
        ),
    );
    table.insert(
        ("s2wrap".to_string(), "1.0.0".to_string()),
        fake_result(
            "s2wrap",
            "1.0.0",
            None,
            serde_json::json!({
                "name": "s2wrap",
                "version": "1.0.0",
                "dependencies": { "consumer2": "1.0.0" },
            }),
        ),
    );
    // pkg-b reaches `s2wrap` through `bwrap` so both importers see it at
    // depth 1 and the children-owner claim falls to pkg-a2 (lower
    // importer order), a direct depth-0 reference would make pkg-b the
    // owner and no cross-importer sharing would occur.
    table.insert(
        ("bwrap".to_string(), "1.0.0".to_string()),
        fake_result(
            "bwrap",
            "1.0.0",
            None,
            serde_json::json!({
                "name": "bwrap",
                "version": "1.0.0",
                "dependencies": { "s2wrap": "1.0.0" },
            }),
        ),
    );
    table.insert(
        ("consumer2".to_string(), "1.0.0".to_string()),
        fake_result(
            "consumer2",
            "1.0.0",
            None,
            serde_json::json!({
                "name": "consumer2",
                "version": "1.0.0",
                "peerDependencies": { "peerpkg": "*" },
            }),
        ),
    );
    for version in ["1.0.0", "2.0.0"] {
        table.insert(
            ("peerpkg".to_string(), version.to_string()),
            fake_result(
                "peerpkg",
                version,
                None,
                serde_json::json!({ "name": "peerpkg", "version": version }),
            ),
        );
    }
    // `peerx` keeps `mid`'s subtree non-pure: `consumer` resolves it
    // against the importer's own direct dep, so the subtree's verdict
    // enters the peers cache (pure subtrees bypass it) and pkg-b's
    // revisit exercises the cache-replay path under test.
    table.insert(
        ("peerx".to_string(), "1.0.0".to_string()),
        fake_result(
            "peerx",
            "1.0.0",
            None,
            serde_json::json!({ "name": "peerx", "version": "1.0.0" }),
        ),
    );
    let resolver = RecordingResolver { table, seen: Mutex::new(HashMap::default()) };
    let (tmp_root, root_manifest) = fake_manifest(serde_json::json!({ "peerpkg": "1.0.0" }));
    let (tmp_a, a_manifest) =
        fake_manifest(serde_json::json!({ "mid": "1.0.0", "peerx": "1.0.0" }));
    let (tmp_a2, a2_manifest) = fake_manifest(serde_json::json!({ "holder": "1.0.0" }));
    let (tmp_b, b_manifest) =
        fake_manifest(serde_json::json!({ "mid": "1.0.0", "bwrap": "1.0.0", "peerx": "1.0.0" }));
    let importers = [
        WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest },
        WorkspaceImporter { id: "pkg-a".to_string(), manifest: &a_manifest },
        WorkspaceImporter { id: "pkg-a2".to_string(), manifest: &a2_manifest },
        WorkspaceImporter { id: "pkg-b".to_string(), manifest: &b_manifest },
    ];
    let dirs = [tmp_root.path(), tmp_a.path(), tmp_a2.path(), tmp_b.path()];

    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    opts.peers.resolve_peers_from_workspace_root = true;
    let mut next = 0;
    let result = resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |_| {
        let dir = dirs[next].to_path_buf();
        next += 1;
        let mut opts = importer_opts(dir, None);
        opts.peers.auto_install_peers = true;
        opts.peers.resolve_peers_from_workspace_root = true;
        opts
    })
    .await
    .unwrap();

    // Under pkg-a2, `consumer2` binds to holder's peerpkg@2.0.0.
    let a2_direct =
        result.peers.direct_dependencies_by_importer.get("pkg-a2").expect("pkg-a2 importer");
    assert_eq!(
        a2_direct.get("holder").map(std::string::ToString::to_string),
        Some("holder@1.0.0".to_string()),
        "holder satisfies its subtree's peer internally",
    );
    let a_direct =
        result.peers.direct_dependencies_by_importer.get("pkg-a").expect("pkg-a importer");
    assert_eq!(
        a_direct.get("mid").map(std::string::ToString::to_string),
        Some("mid@1.0.0(peerx@1.0.0)".to_string()),
        "consumer's peerx resolves against pkg-a's direct dep",
    );

    // Under pkg-b, `consumer2` has no provider in its own tree: its peer
    // must fall back to the workspace root's peerpkg@1.0.0, not bind to
    // the peerpkg@2.0.0 provider a reused subtree's walk resolved.
    let b_direct =
        result.peers.direct_dependencies_by_importer.get("pkg-b").expect("pkg-b importer");
    assert_eq!(
        b_direct.get("bwrap").map(std::string::ToString::to_string),
        Some("bwrap@1.0.0(peerpkg@1.0.0)".to_string()),
        "pkg-b's own consumers must not inherit a reused subtree's provider",
    );
    assert_eq!(
        b_direct.get("mid").map(std::string::ToString::to_string),
        Some("mid@1.0.0(peerx@1.0.0)".to_string()),
    );
}

#[tokio::test]
async fn finalized_packages_are_announced_once_their_peer_free_subtree_settles() {
    let announced = announced_finalized_packages(
        serde_json::json!({ "pure": "^1.0.0", "peered": "^1.0.0" }),
        HashMap::from_iter([
            table_entry("pure", serde_json::json!({ "dependencies": { "leaf": "^1.0.0" } })),
            table_entry("leaf", serde_json::json!({})),
            table_entry(
                "peered",
                serde_json::json!({
                    "dependencies": { "leaf": "^1.0.0" },
                    "peerDependencies": { "react": "*" },
                    "peerDependenciesMeta": { "react": { "optional": true } },
                }),
            ),
        ]),
    )
    .await;
    // `peered` declares a peer, so neither it nor its dep path is final;
    // `pure` and `leaf` are, and `pure` is announced with its edge.
    assert_eq!(
        announced,
        vec![
            ("leaf@1.0.0".to_string(), vec![]),
            ("pure@1.0.0".to_string(), vec!["leaf@1.0.0".to_string()]),
        ],
    );
}

#[tokio::test]
async fn finalized_packages_include_peer_free_cycles() {
    let announced = announced_finalized_packages(
        serde_json::json!({ "ping": "^1.0.0" }),
        HashMap::from_iter([
            table_entry("ping", serde_json::json!({ "dependencies": { "pong": "^1.0.0" } })),
            table_entry("pong", serde_json::json!({ "dependencies": { "ping": "^1.0.0" } })),
        ]),
    )
    .await;
    let ids = announced
        .iter()
        .map(|(id, _)| id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, ["ping@1.0.0", "pong@1.0.0"]);
}

#[tokio::test]
async fn a_cycle_with_a_peer_below_it_is_not_finalized() {
    let announced = announced_finalized_packages(
        serde_json::json!({ "cycle-a": "^1.0.0" }),
        HashMap::from_iter([
            table_entry(
                "cycle-a",
                serde_json::json!({ "dependencies": { "cycle-b": "^1.0.0", "peered": "^1.0.0" } }),
            ),
            table_entry("cycle-b", serde_json::json!({ "dependencies": { "cycle-a": "^1.0.0" } })),
            table_entry(
                "peered",
                serde_json::json!({
                    "peerDependencies": { "react": "*" },
                    "peerDependenciesMeta": { "react": { "optional": true } },
                }),
            ),
        ]),
    )
    .await;
    assert_eq!(announced, vec![]);
}

#[tokio::test]
async fn warm_up_skips_dependencies_a_package_declares_as_its_own_peers() {
    // `p` lists `q` both as a dependency and as a peer. Under
    // autoInstallPeers the walk drops the dependency edge and resolves
    // the peer at the importer, so the dependency range must never be
    // asked for, not even speculatively two levels down.
    let resolver = WarmupProbeResolver::new(HashMap::from_iter([
        caret_entry("a", deps(&[("p", "^1.0.0")])),
        caret_entry(
            "p",
            serde_json::json!({
                "dependencies": { "q": "^2.0.0" },
                "peerDependencies": { "q": "^1.0.0" },
            }),
        ),
        caret_entry("q", serde_json::json!({})),
        (
            ("q".to_string(), "^2.0.0".to_string()),
            fake_result("q", "2.0.0", None, serde_json::json!({})),
        ),
    ]));
    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    let result =
        resolve_single_importer(&resolver, serde_json::json!({ "a": "^1.0.0" }), opts, None)
            .await
            .expect("resolve");
    assert_eq!(graph_versions_of(&result, "q"), ["1.0.0"]);
    assert_eq!(resolver.calls_for("q", "^2.0.0"), 0);
}

async fn project_relative_root_dep_is_not_a_provider(local: &str, manifest: ManifestAvailability) {
    let (_root_tmp, root_manifest) = fake_manifest(serde_json::json!({ "real-peer": local }));
    let (_app_tmp, app_manifest) = fake_manifest(serde_json::json!({ "consumer": "1.0.0" }));
    let importers = vec![
        WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest },
        WorkspaceImporter { id: "app-b".to_string(), manifest: &app_manifest },
    ];
    let mut unnamed = fake_result(
        "real-peer",
        "1.0.0",
        None,
        serde_json::json!({ "name": "real-peer", "version": "1.0.0" }),
    );
    unnamed.package.name_ver = None;
    if matches!(manifest, ManifestAvailability::Absent) {
        unnamed.package.manifest = None;
    }
    unnamed.normalized_bare_specifier = Some(local.to_string());
    unnamed.id = pnpm_resolving_resolver_base::PkgResolutionId::from(local.to_string());
    let resolver = RecordingResolver {
        table: HashMap::from_iter([
            (("real-peer".to_string(), local.to_string()), unnamed),
            (
                ("real-peer".to_string(), "^1.0.0".to_string()),
                fake_result(
                    "real-peer",
                    "1.9.9",
                    None,
                    serde_json::json!({ "name": "real-peer", "version": "1.9.9" }),
                ),
            ),
            (
                ("consumer".to_string(), "1.0.0".to_string()),
                fake_result(
                    "consumer",
                    "1.0.0",
                    None,
                    serde_json::json!({
                        "name": "consumer",
                        "version": "1.0.0",
                        "peerDependencies": { "real-peer": "^1.0.0" },
                    }),
                ),
            ),
        ]),
        seen: Mutex::new(HashMap::default()),
    };
    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    opts.peers.resolve_peers_from_workspace_root = true;
    let result =
        resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |importer| {
            let mut importer_opts =
                importer_opts(std::path::PathBuf::from("/repo").join(&importer.id), None);
            importer_opts.peers.resolve_peers_from_workspace_root = true;
            importer_opts
        })
        .await
        .expect("resolve workspace with a project-relative root dep");

    assert_eq!(
        result.peers.direct_dependencies_by_importer["app-b"]["real-peer"].as_str(),
        "real-peer@1.9.9",
        "`{local}` must not be hoisted into app-b",
    );
}

fn optional_peer_carrier_table()
-> HashMap<(String, String), pnpm_resolving_resolver_base::ResolveResult> {
    let mut table = HashMap::default();
    let manifests = [
        serde_json::json!({
            "name": "needs-carrier",
            "version": "1.0.0",
            "peerDependencies": { "carrier": "*" },
            "peerDependenciesMeta": { "carrier": { "optional": true } },
        }),
        serde_json::json!({ "name": "carrier", "version": "1.0.0", "peerDependencies": { "user": "*" } }),
        serde_json::json!({ "name": "user", "version": "1.0.0", "peerDependencies": { "y": "^2.0.0" } }),
        serde_json::json!({ "name": "y", "version": "1.0.0" }),
        serde_json::json!({ "name": "y", "version": "2.0.0" }),
    ];
    for manifest in manifests {
        let name = manifest["name"]
            .as_str()
            .unwrap()
            .to_string();
        let version = manifest["version"]
            .as_str()
            .unwrap()
            .to_string();
        table.insert((name.clone(), version.clone()), fake_result(&name, &version, None, manifest));
    }
    table
}

/// Returns how `pkg-a`'s `needs-carrier` resolved.
async fn resolve_needs_carrier_of_pkg_a(pkg_a_y: &str) -> String {
    let resolver = RecordingResolver {
        table: optional_peer_carrier_table(),
        seen: Mutex::new(HashMap::default()),
    };
    let (tmp_root, root_manifest) = fake_manifest(serde_json::json!({}));
    let (tmp_a, a_manifest) =
        fake_manifest(serde_json::json!({ "needs-carrier": "1.0.0", "y": pkg_a_y }));
    let (tmp_b, b_manifest) =
        fake_manifest(serde_json::json!({ "carrier": "1.0.0", "user": "1.0.0", "y": "2.0.0" }));
    let importers = [
        WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest },
        WorkspaceImporter { id: "pkg-a".to_string(), manifest: &a_manifest },
        WorkspaceImporter { id: "pkg-b".to_string(), manifest: &b_manifest },
    ];
    let dirs = [tmp_root.path(), tmp_a.path(), tmp_b.path()];

    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    opts.peers.dedupe_peer_dependents = PeerDependentsDedupe::On;
    let mut next = 0;
    let result = resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |_| {
        let dir = dirs[next].to_path_buf();
        next += 1;
        importer_opts(dir, None)
    })
    .await
    .unwrap();

    result.peers.direct_dependencies_by_importer["pkg-a"]["needs-carrier"].to_string()
}

/// <https://github.com/orgs/pnpm/discussions/17718>
#[tokio::test]
async fn an_optional_peer_is_not_supplied_when_a_required_peer_it_brings_in_rejects_the_importers_version()
 {
    assert_eq!(resolve_needs_carrier_of_pkg_a("1.0.0").await, "needs-carrier@1.0.0");
}

#[tokio::test]
async fn an_optional_peer_is_supplied_when_the_required_peers_it_brings_in_accept_the_importers_versions()
 {
    assert!(
        resolve_needs_carrier_of_pkg_a("2.0.0").await
            .starts_with("needs-carrier@1.0.0(carrier@1.0.0"),
    );
}

#[tokio::test]
async fn project_scoped_optional_peers_stay_unbound_across_cyclic_peer_variants() {
    let mut table = HashMap::default();
    let manifests = [
        serde_json::json!({
            "name": "x",
            "version": "1.0.0",
            "dependencies": { "y": "1.0.0", "z": "1.0.0" },
        }),
        serde_json::json!({
            "name": "y",
            "version": "1.0.0",
            "dependencies": { "z": "1.0.0" },
            "peerDependencies": { "z": "1.0.0" },
        }),
        serde_json::json!({
            "name": "z",
            "version": "1.0.0",
            "dependencies": { "p": "1.0.0" },
            "peerDependencies": { "y": "1.0.0" },
        }),
        serde_json::json!({
            "name": "p",
            "version": "1.0.0",
            "dependencies": { "v": "1.0.0" },
            "peerDependencies": { "w": "*" },
            "peerDependenciesMeta": { "w": { "optional": true } },
        }),
        serde_json::json!({
            "name": "w",
            "version": "1.0.0",
            "dependencies": { "t": "1.0.0" },
        }),
        serde_json::json!({
            "name": "v",
            "version": "1.0.0",
            "peerDependencies": { "t": "*" },
            "peerDependenciesMeta": { "t": { "optional": true } },
        }),
        serde_json::json!({ "name": "t", "version": "1.0.0" }),
    ];
    for manifest in manifests {
        let name = manifest["name"]
            .as_str()
            .unwrap()
            .to_string();
        table.insert(
            (name.clone(), "1.0.0".to_string()),
            fake_result(&name, "1.0.0", None, manifest),
        );
    }
    let resolver = RecordingResolver { table, seen: Mutex::new(HashMap::default()) };
    let (tmp_root, root_manifest) = fake_manifest(serde_json::json!({}));
    let (tmp_other, other_manifest) =
        fake_manifest(serde_json::json!({ "x": "1.0.0", "w": "1.0.0" }));
    let (tmp_app, app_manifest) = fake_manifest(serde_json::json!({ "x": "1.0.0", "v": "1.0.0" }));
    let importers = [
        WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest },
        WorkspaceImporter { id: "a-other".to_string(), manifest: &other_manifest },
        WorkspaceImporter { id: "app".to_string(), manifest: &app_manifest },
    ];
    let dirs = [tmp_root.path(), tmp_other.path(), tmp_app.path()];

    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    opts.peers.dedupe_peer_dependents = PeerDependentsDedupe::OnWithProjectScopedOptionalPeers;
    let mut next = 0;
    let result = resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |_| {
        let dir = dirs[next].to_path_buf();
        next += 1;
        let mut importer = importer_opts(dir, None);
        importer.peers.dedupe_peer_dependents =
            PeerDependentsDedupe::OnWithProjectScopedOptionalPeers;
        importer
    })
    .await
    .unwrap();

    let app_x = &result.peers.direct_dependencies_by_importer["app"]["x"];
    let app_y = &result.peers.graph[app_x].edges.children["y"];
    let app_z = &result.peers.graph[app_y].edges.children["z"];
    let app_p = &result.peers.graph[app_z].edges.children["p"];
    assert_eq!(app_p.as_str(), "p@1.0.0");
    assert_eq!(result.peers.graph[app_p].edges.children["v"].as_str(), "v@1.0.0");
    assert_eq!(result.peers.direct_dependencies_by_importer["app"]["v"].as_str(), "v@1.0.0");

    let other_x = &result.peers.direct_dependencies_by_importer["a-other"]["x"];
    let other_y = &result.peers.graph[other_x].edges.children["y"];
    let other_z = &result.peers.graph[other_y].edges.children["z"];
    let other_p = &result.peers.graph[other_z].edges.children["p"];
    assert_eq!(other_p.as_str(), "p@1.0.0(t@1.0.0)(w@1.0.0)");
    assert_eq!(result.peers.graph[other_p].edges.children["v"].as_str(), "v@1.0.0(t@1.0.0)");
}

/// `linter` has an optional peer on `plugin`. `toolkit` resolves
/// `plugin@1.0.0` for its own `uses-plugin`, which hoists `plugin` to an
/// importer that does not declare it. Returns how `linter` resolved in
/// each importer that has it.
async fn resolve_linters(
    linter_plugin_range: &str,
    importer_deps: &[(&str, serde_json::Value)],
    dedupe: PeerDependentsDedupe,
) -> BTreeMap<String, String> {
    let mut table = HashMap::default();
    let manifests = [
        serde_json::json!({
            "name": "linter",
            "version": "2.0.0",
            "peerDependencies": { "plugin": linter_plugin_range },
            "peerDependenciesMeta": { "plugin": { "optional": true } },
        }),
        serde_json::json!({
            "name": "toolkit",
            "version": "1.0.0",
            "dependencies": { "uses-plugin": "1.0.0", "plugin": "1.0.0" },
        }),
        serde_json::json!({
            "name": "uses-plugin",
            "version": "1.0.0",
            "peerDependencies": { "plugin": "^1.0.0" },
            "peerDependenciesMeta": { "plugin": { "optional": true } },
        }),
        serde_json::json!({ "name": "plugin", "version": "1.0.0" }),
        serde_json::json!({
            "name": "a-wrapper",
            "version": "1.0.0",
            "dependencies": { "linter": "2.0.0", "plugin": "1.0.0" },
        }),
    ];
    for manifest in manifests {
        let name = manifest["name"]
            .as_str()
            .unwrap()
            .to_string();
        let version = manifest["version"]
            .as_str()
            .unwrap()
            .to_string();
        table.insert((name.clone(), version.clone()), fake_result(&name, &version, None, manifest));
    }
    let resolver = RecordingResolver { table, seen: Mutex::new(HashMap::default()) };
    let manifests: Vec<_> = importer_deps
        .iter()
        .map(|(_, deps)| fake_manifest(deps.clone()))
        .collect();
    let importers: Vec<_> = importer_deps
        .iter()
        .zip(&manifests)
        .map(|((id, _), (_, manifest))| WorkspaceImporter { id: (*id).to_string(), manifest })
        .collect();

    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    opts.peers.dedupe_peer_dependents = dedupe;
    let mut next = 0;
    let result = resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |_| {
        let dir = manifests[next].0.path().to_path_buf();
        next += 1;
        importer_opts(dir, None)
    })
    .await
    .unwrap();

    result.peers.direct_dependencies_by_importer
        .into_iter()
        .filter_map(|(id, deps)| Some((id, deps.get("linter")?.to_string())))
        .collect()
}

async fn resolve_linter_beside_hoisted_plugin(linter_plugin_range: &str) -> String {
    let linters = resolve_linters(
        linter_plugin_range,
        &[(".", serde_json::json!({ "linter": "2.0.0", "toolkit": "1.0.0" }))],
        PeerDependentsDedupe::On,
    )
    .await;
    linters["."].clone()
}

/// <https://github.com/pnpm/pnpm/issues/18162>
#[tokio::test]
async fn a_hoisted_peer_provider_outside_the_range_does_not_supply_an_optional_peer() {
    assert_eq!(resolve_linter_beside_hoisted_plugin("^2.0.0").await, "linter@2.0.0");
}

#[tokio::test]
async fn a_hoisted_peer_provider_inside_the_range_supplies_an_optional_peer() {
    assert_eq!(resolve_linter_beside_hoisted_plugin(">=1.0.0").await, "linter@2.0.0(plugin@1.0.0)");
}

/// `a` gets `plugin` hoisted from `toolkit`, and `b` declares the same
/// `plugin@1.0.0`.
fn linter_importer_deps(id: &str) -> serde_json::Value {
    if id == "a" {
        serde_json::json!({ "linter": "2.0.0", "toolkit": "1.0.0" })
    } else {
        serde_json::json!({ "linter": "2.0.0", "plugin": "1.0.0" })
    }
}

/// In each importer, `linter` binds as its own provider decides, whichever
/// importer is walked first.
#[tokio::test]
async fn another_importers_hoist_does_not_change_a_declared_optional_peer_provider() {
    for (first, second) in [("a", "b"), ("b", "a")] {
        let linters = resolve_linters(
            "^2.0.0",
            &[
                (".", serde_json::json!({})),
                (first, linter_importer_deps(first)),
                (second, linter_importer_deps(second)),
            ],
            PeerDependentsDedupe::Off,
        )
        .await;
        assert_eq!(linters["a"], "linter@2.0.0", "{first} walked first");
        assert_eq!(linters["b"], "linter@2.0.0(plugin@1.0.0)", "{first} walked first");
    }
}

/// `a-wrapper` declares `plugin`, so its `linter` binds it, and the walk
/// caches that binding before it reaches the importer's own `linter`.
#[tokio::test]
async fn a_cached_binding_to_a_declared_provider_does_not_bind_an_optional_peer_to_a_hoisted_one() {
    let linters = resolve_linters(
        "^2.0.0",
        &[(
            ".",
            serde_json::json!({ "a-wrapper": "1.0.0", "linter": "2.0.0", "toolkit": "1.0.0" }),
        )],
        PeerDependentsDedupe::Off,
    )
    .await;
    assert_eq!(linters["."], "linter@2.0.0");
}

/// `b` peer-depends on `a`, and `d` deep under `b` peer-depends on `b`. `x`
/// brings in `a@2.0.0`, whose own `b` takes that `a`, so the importer's hoisted
/// `b` does not stand in for it.
#[tokio::test]
async fn a_hoisted_peer_provider_does_not_stand_in_for_one_whose_peer_differs() {
    let mut table = HashMap::default();
    let manifests = [
        serde_json::json!({ "name": "a", "version": "1.0.0", "dependencies": { "b": "1.0.0" } }),
        serde_json::json!({ "name": "a", "version": "2.0.0", "dependencies": { "b": "1.0.0" } }),
        serde_json::json!({
            "name": "b",
            "version": "1.0.0",
            "dependencies": { "c": "1.0.0" },
            "peerDependencies": { "a": "*" },
        }),
        serde_json::json!({ "name": "c", "version": "1.0.0", "dependencies": { "d": "1.0.0" } }),
        serde_json::json!({ "name": "d", "version": "1.0.0", "peerDependencies": { "b": "*" } }),
        serde_json::json!({ "name": "x", "version": "1.0.0", "dependencies": { "a": "2.0.0" } }),
    ];
    for manifest in manifests {
        let name = manifest["name"]
            .as_str()
            .unwrap()
            .to_string();
        let version = manifest["version"]
            .as_str()
            .unwrap()
            .to_string();
        table.insert((name.clone(), version.clone()), fake_result(&name, &version, None, manifest));
    }
    let resolver = RecordingResolver { table, seen: Mutex::new(HashMap::default()) };
    let (tmp_root, root_manifest) =
        fake_manifest(serde_json::json!({ "a": "1.0.0", "x": "1.0.0" }));
    let importers = [WorkspaceImporter { id: ".".to_string(), manifest: &root_manifest }];

    let mut opts = workspace_opts(false, false);
    opts.peers.auto_install_peers = true;
    let result = resolve_workspace(&resolver, &importers, &[DependencyGroup::Prod], opts, |_| {
        importer_opts(tmp_root.path().to_path_buf(), None)
    })
    .await
    .unwrap();

    let mut d_variants: Vec<String> = result.peers.graph
        .keys()
        .map(ToString::to_string)
        .filter(|dep_path| dep_path.starts_with("d@"))
        .collect();
    d_variants.sort();
    assert_eq!(d_variants, ["d@1.0.0(b@1.0.0(a@1.0.0))", "d@1.0.0(b@1.0.0(a@2.0.0))"]);
}
