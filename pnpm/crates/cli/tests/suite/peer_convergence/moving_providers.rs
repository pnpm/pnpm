use crate::_utils::{
    ManifestDeps,
    WorkspaceFixture,
    assert_success,
    read_v11_bundle_path,
};
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
};
use pnpm_testing_utils_registry::registry::TestRegistry;
use serde_json::{
    Value,
    json,
};
use std::{
    ffi::OsStr,
    fs,
    path::Path,
};

#[derive(Clone, Copy)]
enum ProviderLockfile {
    DirectDependency,
    OrphanedPeer,
}

#[derive(Clone, Copy)]
enum ConsumerChange {
    Pinned,
    NewSpecifier,
    UpdateWithinRange,
}

#[test]
fn a_changed_sibling_peer_range_can_upgrade_but_cannot_downgrade_a_direct_dependency() {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name": "provider", "version": "1.0.0"}),
            json!({"name": "provider", "version": "1.1.0"}),
            json!({"name": "provider", "version": "1.2.0"}),
            json!({"name": "other", "version": "1.0.0", "dependencies": {"nested": "1.0.0"}}),
            json!({"name": "nested", "version": "1.0.0", "peerDependencies": {"provider": "<1.2.0"}}),
            json!({"name": "consumer", "version": "1.0.0", "peerDependencies": {"provider": "^1.0.0"}}),
            json!({"name": "consumer", "version": "1.1.0", "peerDependencies": {"provider": "^1.1.0"}}),
            json!({"name": "consumer", "version": "1.3.0", "peerDependencies": {"provider": "^1.3.0"}}),
            json!({"name": "consumer", "version": "1.2.0", "peerDependencies": {"provider": "~1.0.0"}}),
        ],
    );
    // The unrelated project must keep its own resolution of `provider`.
    fixture.append_workspace_yaml("autoDedupe: false\n");
    for (provider, consumer) in [("1.0.0", "1.0.0"), ("^1.0.0", "1.0.0"), ("^1.0.0", "1.1.0")] {
        fixture.project(
            "unrelated",
            "unrelated",
            ManifestDeps { prod: &[("provider", provider)], ..Default::default() },
        );
        fixture.write_root_manifest(
            "root",
            ManifestDeps {
                prod: &[("provider", provider), ("consumer", consumer), ("other", "1.0.0")],
                ..Default::default()
            },
        );
        assert_success(&fixture.command_at(&fixture.workspace, ["install"]));
    }
    let lockfile = fixture.wanted();
    let direct = lockfile.importers["."].dependencies.as_ref().unwrap();
    let provider = &direct[&"provider".parse().unwrap()];
    assert_eq!(provider.version.to_string(), "1.1.0");
    assert_eq!(provider.specifier, "^1.0.0");
    let unrelated = lockfile.importers["packages/unrelated"].dependencies.as_ref().unwrap();
    assert_eq!(unrelated[&"provider".parse().unwrap()].version.to_string(), "1.0.0");
    assert_success(&fixture.command_at(&fixture.workspace, ["peers", "check"]));
    assert_success(&fixture.command_at(&fixture.workspace, ["install", "--frozen-lockfile"]));

    for (consumer, required) in [("1.2.0", "~1.0.0"), ("1.3.0", "^1.3.0")] {
        for version in ["1.1.0", consumer] {
            fixture.write_root_manifest(
                "root",
                ManifestDeps {
                    prod: &[("provider", "^1.0.0"), ("consumer", version)],
                    ..Default::default()
                },
            );
            assert_success(&fixture.command_at(&fixture.workspace, ["install"]));
        }
        let check = fixture.command_at(&fixture.workspace, ["peers", "check", "--json"]);
        assert_eq!(check.status.code(), Some(1), "{check:?}");
        let issues: Value = serde_json::from_slice(&check.stdout).unwrap();
        let bad = &issues["."]["bad"]["provider"][0];
        assert_eq!(bad["wantedRange"], required, "{issues:#}");
        assert_eq!(bad["foundVersion"], "1.1.0", "{issues:#}");
    }
}

#[test]
fn adding_a_peer_consumer_upgrades_a_locked_direct_dependency() {
    let manifests = [
        json!({"name": "provider", "version": "1.0.0"}),
        json!({"name": "provider", "version": "1.1.0"}),
        json!({"name": "consumer", "version": "1.0.0", "peerDependencies": {"provider": "^1.1.0"}}),
        json!({"name": "any", "version": "1.0.0", "peerDependencies": {"provider": ""}}),
    ];
    let installs: [&[(&str, &str)]; 3] = [
        &[("provider", "1.0.0"), ("any", "1.0.0")],
        &[("provider", "^1.0.0"), ("any", "1.0.0")],
        &[("provider", "^1.0.0"), ("any", "1.0.0"), ("consumer", "1.0.0")],
    ];
    assert_direct_versions(manifests, &installs, &[("provider", "1.1.0")]);
}

#[test]
fn a_direct_peer_upgrade_unblocks_an_upgrade_it_previously_excluded() {
    let manifests = [
        json!({"name": "a", "version": "1.0.0"}),
        json!({"name": "a", "version": "1.1.0"}),
        json!({"name": "b", "version": "1.0.0", "peerDependencies": {"a": "<1.1.0"}}),
        json!({"name": "b", "version": "1.1.0", "peerDependencies": {"a": "^1.1.0"}}),
        json!({"name": "consumer", "version": "1.0.0"}),
        json!({"name": "consumer", "version": "1.1.0", "peerDependencies": {"a": "^1.1.0", "b": "^1.1.0"}}),
    ];
    let installs: [&[(&str, &str)]; 3] = [
        &[("a", "1.0.0"), ("b", "1.0.0"), ("consumer", "1.0.0")],
        &[("a", "^1.0.0"), ("b", "^1.0.0"), ("consumer", "1.0.0")],
        &[("a", "^1.0.0"), ("b", "^1.0.0"), ("consumer", "1.1.0")],
    ];
    assert_direct_versions(manifests, &installs, &[("a", "1.1.0"), ("b", "1.1.0")]);
}

#[test]
fn a_direct_peer_upgrade_upgrades_the_provider_its_new_version_requires() {
    let manifests = [
        json!({"name": "a", "version": "1.0.0", "peerDependencies": {"b": "^1.0.0"}}),
        json!({"name": "a", "version": "1.1.0", "peerDependencies": {"b": "^1.1.0"}}),
        json!({"name": "b", "version": "1.0.0"}),
        json!({"name": "b", "version": "1.1.0"}),
        json!({"name": "consumer", "version": "1.0.0"}),
        json!({"name": "consumer", "version": "1.1.0", "peerDependencies": {"a": "^1.1.0"}}),
    ];
    let installs: [&[(&str, &str)]; 3] = [
        &[("a", "1.0.0"), ("b", "1.0.0"), ("consumer", "1.0.0")],
        &[("a", "^1.0.0"), ("b", "^1.0.0"), ("consumer", "1.0.0")],
        &[("a", "^1.0.0"), ("b", "^1.0.0"), ("consumer", "1.1.0")],
    ];
    assert_direct_versions(manifests, &installs, &[("a", "1.1.0"), ("b", "1.1.0")]);
}

#[test]
fn a_changed_dependency_upgrades_the_direct_provider_its_child_requires() {
    let manifests = [
        json!({"name": "provider", "version": "1.0.0"}),
        json!({"name": "provider", "version": "1.1.0"}),
        json!({"name": "child", "version": "1.0.0", "peerDependencies": {"provider": "^1.1.0"}}),
        json!({"name": "wrapper", "version": "1.0.0"}),
        json!({"name": "wrapper", "version": "1.1.0", "dependencies": {"child": "1.0.0"}}),
    ];
    let installs: [&[(&str, &str)]; 3] = [
        &[("provider", "1.0.0"), ("wrapper", "1.0.0")],
        &[("provider", "^1.0.0"), ("wrapper", "1.0.0")],
        &[("provider", "^1.0.0"), ("wrapper", "1.1.0")],
    ];
    assert_direct_versions(manifests, &installs, &[("provider", "1.1.0")]);
}

#[test]
fn a_child_bound_to_its_parents_own_provider_keeps_the_direct_provider() {
    let manifests = [
        json!({"name": "provider", "version": "1.0.0"}),
        json!({"name": "provider", "version": "1.1.0"}),
        json!({"name": "child", "version": "1.0.0", "peerDependencies": {"provider": "^1.1.0"}}),
        json!({"name": "wrapper", "version": "1.0.0"}),
        json!({
            "name": "wrapper",
            "version": "1.1.0",
            "dependencies": {"child": "1.0.0", "provider": "1.1.0"},
        }),
    ];
    let installs: [&[(&str, &str)]; 3] = [
        &[("provider", "1.0.0"), ("wrapper", "1.0.0")],
        &[("provider", "^1.0.0"), ("wrapper", "1.0.0")],
        &[("provider", "^1.0.0"), ("wrapper", "1.1.0")],
    ];
    assert_direct_versions(manifests, &installs, &[("provider", "1.0.0")]);
}

#[test]
fn a_child_bound_to_its_parents_aliased_provider_keeps_the_direct_provider() {
    let manifests = [
        json!({"name": "provider", "version": "1.0.0"}),
        json!({"name": "provider", "version": "1.1.0"}),
        json!({"name": "child", "version": "1.0.0", "peerDependencies": {"provider": "^1.1.0"}}),
        json!({"name": "wrapper", "version": "1.0.0"}),
        json!({
            "name": "wrapper",
            "version": "1.1.0",
            "dependencies": {"child": "1.0.0", "local-provider": "npm:provider@1.1.0"},
        }),
    ];
    let installs: [&[(&str, &str)]; 3] = [
        &[("provider", "1.0.0"), ("wrapper", "1.0.0")],
        &[("provider", "^1.0.0"), ("wrapper", "1.0.0")],
        &[("provider", "^1.0.0"), ("wrapper", "1.1.0")],
    ];
    assert_direct_versions(manifests, &installs, &[("provider", "1.0.0")]);
}

#[test]
fn a_child_unmet_only_in_another_project_upgrades_the_direct_provider() {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name": "provider", "version": "1.0.0"}),
            json!({"name": "provider", "version": "1.1.0"}),
            json!({"name": "child", "version": "1.0.0", "peerDependencies": {"provider": "^1.1.0"}}),
            json!({"name": "wrapper", "version": "1.0.0"}),
            json!({"name": "wrapper", "version": "1.1.0", "dependencies": {"child": "1.0.0"}}),
        ],
    );
    fixture.project(
        "other",
        "other",
        ManifestDeps { prod: &[("provider", "1.0.0"), ("child", "1.0.0")], ..Default::default() },
    );
    for (provider, wrapper) in [("1.0.0", "1.0.0"), ("^1.0.0", "1.0.0"), ("^1.0.0", "1.1.0")] {
        fixture.write_root_manifest(
            "root",
            ManifestDeps {
                prod: &[("provider", provider), ("wrapper", wrapper)],
                ..Default::default()
            },
        );
        assert_success(&fixture.command_at(&fixture.workspace, ["install"]));
    }
    let lockfile = fixture.wanted();
    let direct = lockfile.importers["."].dependencies.as_ref().unwrap();
    assert_eq!(direct[&"provider".parse().unwrap()].version.to_string(), "1.1.0");
}

#[test]
fn a_changed_dependency_keeps_a_peer_its_child_already_left_unmet() {
    check_kept_unmet_child_peer(&json!({"provider": "^1.1.0"}), &json!({}));
}

#[test]
fn a_changed_dependency_keeps_an_optional_peer_its_child_already_left_unmet() {
    check_kept_unmet_child_peer(
        &json!({"provider": "^1.1.0"}),
        &json!({"provider": {"optional": true}}),
    );
}

#[test]
fn an_own_dependency_elsewhere_does_not_hide_a_new_peer() {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name": "provider", "version": "1.0.0"}),
            json!({"name": "provider", "version": "1.1.0"}),
            json!({
                "name": "child",
                "version": "1.0.0",
                "dependencies": {"provider": "1.0.0"},
                "peerDependencies": {"provider": "^1.1.0"},
                "peerDependenciesMeta": {"provider": {"optional": true}},
            }),
            json!({"name": "wrapper", "version": "1.0.0"}),
            json!({"name": "wrapper", "version": "1.1.0", "dependencies": {"child": "1.0.0"}}),
        ],
    );
    fixture.project(
        "linked",
        "linked",
        ManifestDeps { prod: &[("child", "1.0.0")], ..Default::default() },
    );
    for (provider, wrapper) in [("1.0.0", "1.0.0"), ("^1.0.0", "1.0.0"), ("^1.0.0", "1.1.0")] {
        fixture.write_root_manifest(
            "root",
            ManifestDeps {
                prod: &[("provider", provider), ("wrapper", wrapper), ("linked", "workspace:*")],
                ..Default::default()
            },
        );
        assert_success(&fixture.command_at(&fixture.workspace, ["install"]));
    }
    let lockfile = fixture.wanted();
    let direct = lockfile.importers["."].dependencies.as_ref().unwrap();
    assert_eq!(direct[&"provider".parse().unwrap()].version.to_string(), "1.1.0");
}

fn check_kept_unmet_child_peer(peers: &Value, peers_meta: &Value) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name": "provider", "version": "1.0.0"}),
            json!({"name": "provider", "version": "1.1.0"}),
            json!({
                "name": "child",
                "version": "1.0.0",
                "peerDependencies": peers,
                "peerDependenciesMeta": peers_meta,
            }),
            json!({"name": "wrapper", "version": "1.0.0", "dependencies": {"child": "1.0.0"}}),
            json!({"name": "wrapper", "version": "1.1.0", "dependencies": {"child": "1.0.0"}}),
        ],
    );
    for (provider, wrapper) in [("1.0.0", "1.0.0"), ("^1.0.0", "1.0.0"), ("^1.0.0", "1.1.0")] {
        fixture.write_root_manifest(
            "root",
            ManifestDeps {
                prod: &[("provider", provider), ("wrapper", wrapper)],
                ..Default::default()
            },
        );
        assert_success(&fixture.command_at(&fixture.workspace, ["install"]));
    }
    let lockfile = fixture.wanted();
    let direct = lockfile.importers["."].dependencies.as_ref().unwrap();
    assert_eq!(direct[&"provider".parse().unwrap()].version.to_string(), "1.0.0");
    let wrapper = direct[&"wrapper".parse().unwrap()].version.to_string();
    assert_eq!(wrapper.split('(').next(), Some("1.1.0"));
}

fn assert_direct_versions(
    manifests: impl IntoIterator<Item = Value>,
    installs: &[&[(&str, &str)]],
    expected: &[(&str, &str)],
) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(registry_dir.path(), manifests);
    fixture.append_workspace_yaml("autoDedupe: false\n");
    for prod in installs {
        fixture.write_root_manifest("root", ManifestDeps { prod, ..Default::default() });
        assert_success(&fixture.command_at(&fixture.workspace, ["install"]));
    }
    let lockfile = fixture.wanted();
    let direct = lockfile.importers["."].dependencies.as_ref().unwrap();
    for (name, version) in expected {
        let locked = direct[&name.parse().unwrap()].version.to_string();
        assert_eq!(locked.split('(').next(), Some(*version), "{name}");
    }
    assert_success(&fixture.command_at(&fixture.workspace, ["peers", "check"]));
}

#[test]
fn removing_the_last_optional_provider_drops_its_binding() {
    check_optional_provider_removal(
        ConsumerChange::Pinned,
        &["install"],
        ProviderLockfile::DirectDependency,
    );
}

#[test]
fn changing_a_consumer_releases_its_removed_optional_provider() {
    check_optional_provider_removal(
        ConsumerChange::NewSpecifier,
        &["install"],
        ProviderLockfile::OrphanedPeer,
    );
}

#[test]
fn updating_a_consumer_within_its_range_releases_its_removed_optional_provider() {
    check_optional_provider_removal(
        ConsumerChange::UpdateWithinRange,
        &["update", "consumer"],
        ProviderLockfile::OrphanedPeer,
    );
}

#[test]
fn dedupe_drops_an_orphaned_optional_peer_from_an_existing_lockfile() {
    check_optional_provider_removal(
        ConsumerChange::Pinned,
        &["dedupe"],
        ProviderLockfile::OrphanedPeer,
    );
}

#[test]
fn fix_lockfile_drops_an_orphaned_optional_peer_from_an_existing_lockfile() {
    check_optional_provider_removal(
        ConsumerChange::Pinned,
        &["install", "--fix-lockfile"],
        ProviderLockfile::OrphanedPeer,
    );
}

fn check_optional_provider_removal(
    change: ConsumerChange,
    command: &[&str],
    provider: ProviderLockfile,
) {
    let (initial, changed, expected) = match change {
        ConsumerChange::Pinned => ("1.0.0", "1.0.0", "1.0.0"),
        ConsumerChange::NewSpecifier => ("1.0.0", "1.1.0", "1.1.0"),
        ConsumerChange::UpdateWithinRange => ("^1.0.0", "^1.0.0", "1.1.0"),
    };
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    let consumers = ["1.0.0", "1.1.0"].map(|version| {
        json!({
            "name": "consumer",
            "version": version,
            "peerDependencies": {"provider": "*"},
            "peerDependenciesMeta": {"provider": {"optional": true}},
        })
    });
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        consumers
            .into_iter()
            .chain([json!({"name": "provider", "version": "1.0.0"})]),
    );
    fixture.append_workspace_yaml("modulesCacheMaxAge: 0\n");
    let installed_provider = fixture.workspace.join("node_modules/.pnpm/provider@1.0.0");
    let storage = registry_dir.path().join("storage");
    pnpr_fixtures::set_dist_tag(&storage, "consumer", "1.0.0", "latest");
    fixture.write_root_manifest(
        "root",
        ManifestDeps { dev: &[("consumer", initial), ("provider", "1.0.0")], ..Default::default() },
    );
    assert_success(&fixture.command_at(&fixture.workspace, ["install"]));
    assert!(installed_provider.is_dir());
    let mut lockfile = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    assert!(
        lockfile.snapshots
            .as_ref()
            .unwrap()
            .contains_key(&"consumer@1.0.0(provider@1.0.0)".parse().unwrap()),
    );
    match provider {
        ProviderLockfile::DirectDependency => {}
        ProviderLockfile::OrphanedPeer => {
            lockfile.importers
                .get_mut(".")
                .unwrap()
                .dev_dependencies
                .as_mut()
                .unwrap()
                .remove(&"provider".parse().unwrap())
                .unwrap();
            fs::write(fixture.workspace.join("pnpm-lock.yaml"), lockfile.to_yaml_string().unwrap())
                .unwrap();
        }
    }
    pnpr_fixtures::set_dist_tag(&storage, "consumer", "1.1.0", "latest");
    fixture.write_root_manifest(
        "root",
        ManifestDeps { dev: &[("consumer", changed)], ..Default::default() },
    );
    if command == ["dedupe"] {
        let check = fixture.command_at(&fixture.workspace, ["dedupe", "--check"]);
        assert_eq!(check.status.code(), Some(1), "{check:?}");
    }
    assert_success(&fixture.command_at(&fixture.workspace, command));
    let lockfile = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    let snapshots = lockfile.snapshots.unwrap();
    assert!(
        snapshots.contains_key(&format!("consumer@{expected}").parse().unwrap()),
        "{snapshots:?}",
    );
    assert_eq!(snapshots.len(), 1);
    assert_eq!(lockfile.packages.unwrap().len(), 1);
    assert!(!installed_provider.exists());
}

#[test]
fn changing_a_consumer_keeps_optional_peer_pins_on_cycles() {
    for suffix_length in [20, 1000] {
        check_provider_pin(None, "v13", suffix_length);
        if let Some(bundle) = read_v11_bundle_path() {
            check_provider_pin(Some(&bundle), "v9", suffix_length);
        }
    }
}

fn check_provider_pin(bundle: Option<&OsStr>, format: &str, suffix_length: usize) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = cycle_registry(registry_dir.path());
    fixture.append_workspace_yaml(&format!(
        "autoInstallPeers: true\nresolvePeersFromWorkspaceRoot: false\npeersSuffixMaxLength: {suffix_length}\nlockfile:\n  format: {format}\n",
    ));
    fixture.write_root_manifest(
        "root",
        ManifestDeps { prod: &[("cycle-provider", "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "a",
        "app",
        ManifestDeps { prod: &[("cycle-consumer", "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "b",
        "other",
        ManifestDeps { prod: &[("cycle-provider", "2.0.0")], ..Default::default() },
    );
    let install = || install_lockfile(&fixture, bundle);
    install();
    fixture.project(
        "a",
        "app",
        ManifestDeps { prod: &[("cycle-consumer", "2.0.0")], ..Default::default() },
    );
    install();
    let changed = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    assert_updated_consumer_provider(&changed, OptionalPeerSources::of(bundle));
    install();
    let reinstalled = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    dbg!(&changed, &reinstalled);
    assert_eq!(changed, reinstalled, "{bundle:?}, {format}, {suffix_length}");
}

/// Where the pnpm under test takes a missing optional peer from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OptionalPeerSources {
    /// pnpm v11: any project in the workspace.
    Workspace,
    /// pnpm: the project's own dependencies.
    OwnDependencies,
}

impl OptionalPeerSources {
    fn of(bundle: Option<&OsStr>) -> Self {
        match bundle {
            Some(_) => OptionalPeerSources::Workspace,
            None => OptionalPeerSources::OwnDependencies,
        }
    }
}

/// Only other projects install `cycle-provider`. pnpm v11 binds the optional
/// peer to one of them, pnpm leaves it unbound.
fn assert_updated_consumer_provider(lockfile: &Lockfile, sources: OptionalPeerSources) {
    let consumer_name = "cycle-consumer".parse().unwrap();
    let bridge_name = "cycle-bridge".parse().unwrap();
    let provider_name = "cycle-provider".parse().unwrap();
    let consumer = lockfile.importers["packages/a"].dependencies.as_ref().unwrap()[&consumer_name]
        .version
        .resolved_key(&consumer_name)
        .unwrap();
    let snapshots = lockfile.snapshots.as_ref().unwrap();
    let bridge = snapshots[&consumer].dependencies.as_ref().unwrap()[&bridge_name]
        .resolve(&bridge_name)
        .unwrap();
    let optional = snapshots[&bridge].optional_dependencies.as_ref();
    match sources {
        OptionalPeerSources::OwnDependencies => assert!(optional.is_none(), "{bridge}"),
        OptionalPeerSources::Workspace => {
            let provider = optional.unwrap()[&provider_name].resolve(&provider_name).unwrap();
            assert_eq!(provider.without_peer().to_string(), "cycle-provider@2.0.0");
        }
    }
}

fn cycle_registry(root: &Path) -> TestRegistry {
    let manifests = [
        ("cycle-consumer", "1.0.0", json!({ "cycle-provider": "^1.0.0" }), json!({})),
        ("cycle-consumer", "2.0.0", json!({ "cycle-bridge": "*" }), json!({})),
        (
            "cycle-bridge",
            "2.0.0",
            json!({ "cycle-provider": "*" }),
            json!({ "cycle-provider": { "optional": true } }),
        ),
        ("cycle-provider", "1.0.0", json!({ "cycle-bridge": "^2.0.0" }), json!({})),
        ("cycle-provider", "2.0.0", json!({}), json!({})),
    ]
    .map(|(name, version, peers, optional)| {
        json!({
            "name": name,
            "version": version,
            "peerDependencies": peers,
            "peerDependenciesMeta": optional,
        })
    });
    registry_from_manifests(root, manifests)
}

pub(super) fn registry_from_manifests(
    root: &Path,
    manifests: impl IntoIterator<Item = Value>,
) -> TestRegistry {
    let packages = root.join("packages");
    for manifest in manifests {
        let directory = packages
            .join(manifest["name"].as_str().unwrap())
            .join(manifest["version"].as_str().unwrap());
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("package.json"), manifest.to_string()).unwrap();
    }
    let storage = root.join("storage");
    pnpr_fixtures::build_storage_at(&packages, &storage);
    TestRegistry::start_static_with_storage(&storage)
}

pub(super) fn append_v11_compat_workspace_yaml(fixture: &WorkspaceFixture, yaml: &str) {
    let mut content = yaml.to_string();
    if read_v11_bundle_path().is_some() {
        content.push_str("addMissingPeerTypes: false\n");
    }
    fixture.append_workspace_yaml(&content);
}

pub(super) fn install_lockfile(fixture: &WorkspaceFixture, bundle: Option<&OsStr>) {
    let args = ["install", "--lockfile-only", "--no-prefer-frozen-lockfile"];
    let output = match bundle {
        Some(bundle) => fixture.v11_command_at(bundle, &fixture.workspace, args),
        None => fixture.command_at(&fixture.workspace, args),
    };
    assert_success(&output);
}

#[test]
fn changing_a_root_provider_keeps_nested_peer_edges() {
    check_required_cycle(None, "v13");
    if let Some(bundle) = read_v11_bundle_path() {
        check_required_cycle(Some(&bundle), "v9");
    }
}

fn check_required_cycle(bundle: Option<&OsStr>, format: &str) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({ "name": "cycle-source", "version": "1.0.0", "dependencies": { "cycle-middle": "1.0.0" } }),
            json!({ "name": "cycle-source", "version": "2.0.0" }),
            json!({ "name": "cycle-middle", "version": "1.0.0", "dependencies": { "cycle-leaf": "2.0.0" }, "peerDependencies": { "cycle-leaf": "^2.0.0" } }),
            json!({ "name": "cycle-middle", "version": "2.0.0", "dependencies": { "cycle-source": "1.0.0" }, "peerDependencies": { "cycle-source": "^1.0.0" } }),
            json!({ "name": "cycle-leaf", "version": "2.0.0", "dependencies": { "cycle-middle": "2.0.0", "cycle-source": "2.0.0" } }),
        ],
    );
    fixture.append_workspace_yaml(&format!("autoInstallPeers: false\nresolvePeersFromWorkspaceRoot: false\ndedupeInjectedDeps: false\npeersSuffixMaxLength: 20\nlockfile:\n  format: {format}\n"));
    fixture.project(
        "shared",
        "shared",
        ManifestDeps { prod: &[("cycle-middle", "1.0.0")], ..Default::default() },
    );
    let root_manifest = |version| json!({ "name": "root", "version": "1.0.0", "dependencies": { "cycle-source": version, "shared": "workspace:*" }, "dependenciesMeta": { "shared": { "injected": true } } });
    fs::write(fixture.workspace.join("package.json"), root_manifest("2.0.0").to_string()).unwrap();
    install_lockfile(&fixture, bundle);
    fs::write(fixture.workspace.join("package.json"), root_manifest("1.0.0").to_string()).unwrap();
    install_lockfile(&fixture, bundle);
    let changed = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    install_lockfile(&fixture, bundle);
    let reinstalled = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    assert_eq!(nested_provider(&changed), "cycle-source@1.0.0", "{bundle:?}, {format}");
    assert_eq!(nested_provider(&changed), nested_provider(&reinstalled), "{bundle:?}, {format}");
}

fn nested_provider(lockfile: &Lockfile) -> String {
    let shared = "shared".parse().unwrap();
    let mut key = lockfile.importers["."].dependencies.as_ref().unwrap()[&shared]
        .version
        .resolved_key(&shared)
        .unwrap();
    for name in ["cycle-middle", "cycle-leaf", "cycle-middle", "cycle-source"] {
        let name = name.parse().unwrap();
        key = lockfile.snapshots.as_ref().unwrap()[&key].dependencies.as_ref().unwrap()[&name]
            .resolve(&name)
            .unwrap();
    }
    key.without_peer().to_string()
}

#[test]
fn removing_a_direct_provider_keeps_auto_installed_peers_stable() {
    if let Some(bundle) = read_v11_bundle_path() {
        check_removed_provider(Some(&bundle), "v9");
    }
    check_removed_provider(None, "v13");
}

fn check_removed_provider(bundle: Option<&OsStr>, format: &str) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name": "removed-provider", "version": "1.0.0"}),
            json!({"name": "removed-provider", "version": "2.0.0"}),
            json!({"name": "retained-consumer", "version": "2.0.0", "peerDependencies": {"removed-provider": "*"}}),
        ],
    );
    fixture.append_workspace_yaml(&format!(
        "autoInstallPeers: true\nlockfile:\n  format: {format}\n",
    ));
    fixture.write_root_manifest(
        "root",
        ManifestDeps {
            prod: &[("removed-provider", "1.0.0"), ("retained-consumer", "2.0.0")],
            ..Default::default()
        },
    );
    install_lockfile(&fixture, bundle);
    fixture.write_root_manifest(
        "root",
        ManifestDeps { prod: &[("retained-consumer", "2.0.0")], ..Default::default() },
    );
    install_lockfile(&fixture, bundle);
    let changed = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    install_lockfile(&fixture, bundle);
    let reinstalled = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    dbg!(&changed, &reinstalled);
    assert_eq!(changed, reinstalled, "{bundle:?}, {format}");
}

#[test]
fn removing_nested_optional_providers_keeps_peer_bindings_stable() {
    if let Some(bundle) = read_v11_bundle_path() {
        check_nested_removal(Some(&bundle), "v9");
    }
    check_nested_removal(None, "v13");
}

fn check_nested_removal(bundle: Option<&OsStr>, format: &str) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name": "nested-parent", "version": "1.0.0"}),
            json!({"name": "nested-parent", "version": "2.0.0", "dependencies": {"nested-child": "^2.0.0"}}),
            json!({"name": "nested-provider", "version": "1.0.0", "peerDependencies": {"nested-child": "^1.0.0"}}),
            json!({"name": "nested-provider", "version": "2.0.0", "peerDependencies": {"nested-parent": "^2.0.0"}}),
            json!({"name": "nested-child", "version": "1.0.0"}),
            json!({"name": "nested-child", "version": "2.0.0", "peerDependencies": {"nested-provider": "^1.0.0"}, "peerDependenciesMeta": {"nested-provider": {"optional": true}}}),
        ],
    );
    fixture.append_workspace_yaml(&format!("autoInstallPeers: false\nresolvePeersFromWorkspaceRoot: false\ndedupeInjectedDeps: false\npeersSuffixMaxLength: 20\nlockfile:\n  format: {format}\n"));
    fixture.project("shared", "shared", ManifestDeps::default());
    let manifest = |name, deps: Value| {
        let mut manifest = json!({"name": name, "version": "1.0.0", "dependencies": deps, "dependenciesMeta": {"shared": {"injected": true}}});
        manifest["dependencies"]["shared"] = json!("workspace:*");
        manifest
    };
    fs::write(
        fixture.workspace.join("package.json"),
        manifest("root", json!({"nested-provider": "^2.0.0"})).to_string(),
    )
    .unwrap();
    fixture.project("a", "app", ManifestDeps::default());
    fixture.project("b", "other", ManifestDeps::default());
    fs::write(
        fixture.workspace.join("packages/b/package.json"),
        manifest("other", json!({"nested-child": "^2.0.0"})).to_string(),
    )
    .unwrap();
    let steps = [
        json!({"nested-parent": "^2.0.0"}),
        json!({"nested-parent": "^2.0.0", "nested-provider": "^1.0.0"}),
        json!({"nested-provider": "^1.0.0"}),
        json!({}),
    ];
    for dependencies in steps {
        fs::write(
            fixture.workspace.join("packages/a/package.json"),
            manifest("app", dependencies.clone()).to_string(),
        )
        .unwrap();
        install_lockfile(&fixture, bundle);
        let changed = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
        install_lockfile(&fixture, bundle);
        let reinstalled = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
        dbg!(&changed, &reinstalled);
        assert_eq!(changed, reinstalled, "{bundle:?}, {format}, {dependencies}");
    }
}

#[test]
fn adding_a_provider_updates_optional_candidates_children() {
    if let Some(bundle) = read_v11_bundle_path() {
        check_added_provider(Some(&bundle), "v9");
    }
    check_added_provider(None, "v13");
}

fn check_added_provider(bundle: Option<&OsStr>, format: &str) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name": "optional-candidate", "version": "1.0.0"}),
            json!({"name": "optional-candidate", "version": "2.0.0", "dependencies": {"added-provider": "^2.0.0"}, "peerDependencies": {"added-provider": "^2.0.0"}}),
            json!({"name": "added-provider", "version": "1.0.0"}),
            json!({"name": "added-provider", "version": "2.0.0", "peerDependencies": {"optional-candidate": "^1.0.0"}}),
            json!({"name": "optional-consumer", "version": "1.0.0", "peerDependencies": {"optional-candidate": "*"}, "peerDependenciesMeta": {"optional-candidate": {"optional": true}}}),
        ],
    );
    fixture.append_workspace_yaml(&format!("autoInstallPeers: false\nresolvePeersFromWorkspaceRoot: false\nlockfile:\n  format: {format}\n"));
    fixture.write_root_manifest(
        "root",
        ManifestDeps { prod: &[("optional-consumer", "^1.0.0")], ..Default::default() },
    );
    fixture.project(
        "a",
        "app",
        ManifestDeps { prod: &[("added-provider", "^1.0.0")], ..Default::default() },
    );
    install_lockfile(&fixture, bundle);
    fixture.project(
        "a",
        "app",
        ManifestDeps {
            prod: &[("added-provider", "^1.0.0"), ("optional-candidate", "^2.0.0")],
            ..Default::default()
        },
    );
    install_lockfile(&fixture, bundle);
    let first = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    install_lockfile(&fixture, bundle);
    let repeated = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    dbg!(&first, &repeated);
    assert_eq!(first, repeated, "first change: {bundle:?}, {format}");
    assert_optional_candidate_child(&first, OptionalPeerSources::of(bundle));
    fixture.write_root_manifest(
        "root",
        ManifestDeps {
            prod: &[("optional-consumer", "^1.0.0"), ("added-provider", "^1.0.0")],
            ..Default::default()
        },
    );
    install_lockfile(&fixture, bundle);
    let changed = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    install_lockfile(&fixture, bundle);
    let reinstalled = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    dbg!(&changed, &reinstalled);
    assert_eq!(changed, reinstalled, "{bundle:?}, {format}");
}

/// Only `packages/a` installs `optional-candidate`. pnpm v11 binds the
/// root's optional peer to it, pnpm leaves it unbound.
fn assert_optional_candidate_child(lockfile: &Lockfile, sources: OptionalPeerSources) {
    let consumer_name = "optional-consumer".parse().unwrap();
    let candidate_name = "optional-candidate".parse().unwrap();
    let provider_name = "added-provider".parse().unwrap();
    let consumer = lockfile.importers["."].dependencies.as_ref().unwrap()[&consumer_name]
        .version
        .resolved_key(&consumer_name)
        .unwrap();
    let snapshots = lockfile.snapshots.as_ref().unwrap();
    let optional = snapshots[&consumer].optional_dependencies.as_ref();
    let candidate = match sources {
        OptionalPeerSources::OwnDependencies => {
            assert!(optional.is_none(), "{consumer}");
            return;
        }
        OptionalPeerSources::Workspace => {
            optional.unwrap()[&candidate_name].resolve(&candidate_name).unwrap()
        }
    };
    assert_eq!(candidate.without_peer().to_string(), "optional-candidate@2.0.0");
    let provider = snapshots[&candidate].dependencies.as_ref().unwrap()[&provider_name]
        .resolve(&provider_name)
        .unwrap();
    assert_eq!(provider.without_peer().to_string(), "added-provider@2.0.0");
}

#[test]
fn optional_peer_dependency_cycle_is_stable_on_reinstall() {
    if let Some(bundle) = read_v11_bundle_path() {
        check_optional_dependency_cycle(Some(&bundle), "v9");
    }
    check_optional_dependency_cycle(None, "v13");
}

fn check_optional_dependency_cycle(bundle: Option<&OsStr>, format: &str) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name":"p0","version":"2.0.0","dependencies":{"p2":"^1.0.0"}}),
            json!({"name":"p1","version":"1.0.0","dependencies":{"p2":"^1.0.0"}}),
            json!({"name":"p1","version":"2.0.0","dependencies":{"p3":"^1.0.0"}}),
            json!({"name":"p2","version":"1.0.0","dependencies":{"p1":"^2.0.0"},"peerDependencies":{"p1":"^2.0.0"},"peerDependenciesMeta":{"p1":{"optional":true}}}),
            json!({"name":"p3","version":"1.0.0","peerDependencies":{"p2":"^1.0.0"},"peerDependenciesMeta":{"p2":{"optional":true}}}),
        ],
    );
    fixture.append_workspace_yaml(&format!("autoInstallPeers: false\nresolvePeersFromWorkspaceRoot: false\nlockfile:\n  format: {format}\n"));
    fixture.write_root_manifest(
        "root",
        ManifestDeps { prod: &[("p1", "^1.0.0")], ..Default::default() },
    );
    fixture.project("a", "app", ManifestDeps { prod: &[("p0", "^2.0.0")], ..Default::default() });
    fixture.project("b", "other", ManifestDeps { prod: &[("p3", "^1.0.0")], ..Default::default() });
    install_lockfile(&fixture, bundle);
    let fresh = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    install_lockfile(&fixture, bundle);
    let repeated = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    dbg!(&fresh, &repeated);
    assert_eq!(fresh, repeated, "{bundle:?}, {format}");
}

#[test]
fn adding_a_provider_with_a_required_peer_cycle_is_stable() {
    if let Some(bundle) = read_v11_bundle_path() {
        check_required_peer_cycle(Some(&bundle), "v9");
    }
    check_required_peer_cycle(None, "v13");
}

fn check_required_peer_cycle(bundle: Option<&OsStr>, format: &str) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name":"p0","version":"1.0.0","dependencies":{"p1":"^1.0.0"},"peerDependencies":{"p2":"^1.0.0"}}),
            json!({"name":"p1","version":"1.0.0"}),
            json!({"name":"p1","version":"2.0.0","dependencies":{"p0":"^1.0.0"}}),
            json!({"name":"p2","version":"1.0.0","peerDependencies":{"p1":"*"},"peerDependenciesMeta":{"p1":{"optional":true}}}),
        ],
    );
    fixture.append_workspace_yaml(&format!("autoInstallPeers: true\nresolvePeersFromWorkspaceRoot: false\nlockfile:\n  format: {format}\n"));
    fixture.write_root_manifest(
        "root",
        ManifestDeps { prod: &[("p0", "^1.0.0")], ..Default::default() },
    );
    for (directory, name) in [("a", "app"), ("b", "other")] {
        fixture.project(
            directory,
            name,
            ManifestDeps { prod: &[("p0", "^1.0.0")], ..Default::default() },
        );
    }
    install_lockfile(&fixture, bundle);
    fixture.project(
        "a",
        "app",
        ManifestDeps { prod: &[("p0", "^1.0.0"), ("p1", "^2.0.0")], ..Default::default() },
    );
    install_lockfile(&fixture, bundle);
    let changed = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    install_lockfile(&fixture, bundle);
    let repeated = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    dbg!(&changed, &repeated);
    assert_eq!(changed, repeated, "{bundle:?}, {format}");
}

#[test]
fn required_peer_fallback_cycle_is_stable_without_auto_install() {
    if let Some(bundle) = read_v11_bundle_path() {
        check_required_fallback_cycle(Some(&bundle), "v9");
    }
    check_required_fallback_cycle(None, "v13");
}

fn check_required_fallback_cycle(bundle: Option<&OsStr>, format: &str) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name":"p0","version":"1.0.0","dependencies":{"p3":"^2.0.0"}}),
            json!({"name":"p0","version":"2.0.0","dependencies":{"p3":"^1.0.0"}}),
            json!({"name":"p1","version":"1.0.0","dependencies":{"p3":"^1.0.0"},"peerDependencies":{"p3":"^1.0.0"}}),
            json!({"name":"p1","version":"2.0.0","peerDependencies":{"p3":"^1.0.0"}}),
            json!({"name":"p3","version":"1.0.0","dependencies":{"p1":"^2.0.0"},"peerDependencies":{"p1":"^2.0.0"}}),
            json!({"name":"p3","version":"2.0.0","dependencies":{"p0":"^2.0.0"}}),
            json!({"name":"p4","version":"1.0.0","dependencies":{"p1":"^1.0.0"},"peerDependencies":{"p3":"^2.0.0"},"peerDependenciesMeta":{"p3":{"optional":true}}}),
        ],
    );
    fixture.append_workspace_yaml(&format!("autoInstallPeers: false\nresolvePeersFromWorkspaceRoot: false\nlockfile:\n  format: {format}\ncatalog:\n  p0: ^1.0.0\n  p4: ^1.0.0\n"));
    fixture.write_root_manifest(
        "root",
        ManifestDeps { prod: &[("p0", "catalog:"), ("p4", "catalog:")], ..Default::default() },
    );
    install_lockfile(&fixture, bundle);
    let fresh = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    install_lockfile(&fixture, bundle);
    let repeated = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    dbg!(&fresh, &repeated);
    assert_eq!(fresh, repeated, "{bundle:?}, {format}");
}

#[test]
fn adding_a_consumer_to_a_peer_cycle_preserves_required_pins() {
    if let Some(bundle) = read_v11_bundle_path() {
        check_required_peer_pins(Some(&bundle), "v9");
    }
    check_required_peer_pins(None, "v13");
}

fn check_required_peer_pins(bundle: Option<&OsStr>, format: &str) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name":"p0","version":"1.0.0","peerDependencies":{"p2":"^1.0.0"}}),
            json!({"name":"p0","version":"2.0.0"}),
            json!({"name":"p1","version":"1.0.0","dependencies":{"p0":"^2.0.0"}}),
            json!({"name":"p2","version":"1.0.0","peerDependencies":{"p0":"^1.0.0"}}),
            json!({"name":"p3","version":"1.0.0"}),
            json!({"name":"p4","version":"2.0.0","peerDependencies":{"p0":"*","p1":"^1.0.0"}}),
        ],
    );
    fixture.append_workspace_yaml(&format!("autoInstallPeers: true\nresolvePeersFromWorkspaceRoot: false\ninjectWorkspacePackages: true\nlockfile:\n  format: {format}\ncatalog:\n  p2: ^1.0.0\n  p3: ^1.0.0\n  p4: ^2.0.0\n"));
    let shared = fixture.project("shared", "shared", ManifestDeps::default());
    fs::write(
        shared.join("package.json"),
        json!({"name":"shared","version":"1.0.0","peerDependencies":{"p2":"catalog:"}}).to_string(),
    )
    .unwrap();
    fixture.write_root_manifest(
        "root",
        ManifestDeps {
            prod: &[("p3", "catalog:"), ("shared", "workspace:*")],
            ..Default::default()
        },
    );
    install_lockfile(&fixture, bundle);
    fixture.write_root_manifest(
        "root",
        ManifestDeps {
            prod: &[("p3", "catalog:"), ("p4", "catalog:"), ("shared", "workspace:*")],
            ..Default::default()
        },
    );
    install_lockfile(&fixture, bundle);
    let changed = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    let consumer_name = "p4".parse().unwrap();
    let consumer = changed.importers["."].dependencies.as_ref().unwrap()[&consumer_name]
        .version
        .resolved_key(&consumer_name)
        .unwrap();
    let provider_name = "p0".parse().unwrap();
    let provider = changed.snapshots.as_ref().unwrap()[&consumer].dependencies.as_ref().unwrap()
        [&provider_name]
        .resolve(&provider_name)
        .unwrap();
    assert_eq!(provider.without_peer().to_string(), "p0@1.0.0", "{bundle:?}, {format}");

    install_lockfile(&fixture, bundle);
    let repeated = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    assert_eq!(changed, repeated, "{bundle:?}, {format}");
}

#[test]
fn specifier_changes_and_updates_release_required_peer_pins() {
    for change in [PeerPinChange::ConsumerSpecifier, PeerPinChange::NamedUpdate] {
        if let Some(bundle) = read_v11_bundle_path() {
            check_changed_consumer_pin(Some(&bundle), "v9", change);
        }
        check_changed_consumer_pin(None, "v13", change);
    }
}

#[derive(Clone, Copy)]
enum PeerPinChange {
    ConsumerSpecifier,
    NamedUpdate,
}

fn check_changed_consumer_pin(bundle: Option<&OsStr>, format: &str, change: PeerPinChange) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name":"consumer","version":"1.0.0","peerDependencies":{"provider":"*"}}),
            json!({"name":"provider","version":"1.0.0"}),
            json!({"name":"provider","version":"2.0.0"}),
            json!({"name":"other","version":"1.0.0","dependencies":{"provider":"2.0.0"}}),
        ],
    );
    fixture.append_workspace_yaml(&format!("autoInstallPeers: true\nresolvePeersFromWorkspaceRoot: false\nlockfile:\n  format: {format}\n"));
    fixture.write_root_manifest(
        "root",
        ManifestDeps {
            prod: &[("consumer", "1.0.0"), ("provider", "1.0.0"), ("other", "1.0.0")],
            ..Default::default()
        },
    );
    install_lockfile(&fixture, bundle);
    let initial = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    let consumer_name = "consumer".parse().unwrap();
    assert_eq!(
        initial.importers["."].dependencies.as_ref().unwrap()[&consumer_name]
            .version
            .resolved_key(&consumer_name)
            .unwrap()
            .to_string(),
        "consumer@1.0.0(provider@1.0.0)",
        "{bundle:?}, {format}",
    );

    fixture.write_root_manifest(
        "root",
        ManifestDeps {
            prod: &[(
                "consumer",
                match change {
                    PeerPinChange::NamedUpdate => "1.0.0",
                    PeerPinChange::ConsumerSpecifier => "^1.0.0",
                },
            )],
            ..Default::default()
        },
    );
    match change {
        PeerPinChange::NamedUpdate => {
            let args = ["update", "provider", "--depth", "100", "--lockfile-only"];
            let output = match bundle {
                Some(bundle) => fixture.v11_command_at(bundle, &fixture.workspace, args),
                None => fixture.command_at(&fixture.workspace, args),
            };
            assert_success(&output);
        }
        PeerPinChange::ConsumerSpecifier => install_lockfile(&fixture, bundle),
    }
    let changed = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    let alias = "consumer".parse().unwrap();
    let key = changed.importers["."].dependencies.as_ref().unwrap()[&alias]
        .version
        .resolved_key(&alias)
        .unwrap();
    let provider_name = "provider".parse().unwrap();
    let provider = changed.snapshots.as_ref().unwrap()[&key].dependencies.as_ref().unwrap()
        [&provider_name]
        .resolve(&provider_name)
        .unwrap();
    assert_eq!(provider.without_peer().to_string(), "provider@2.0.0", "{bundle:?}, {format}");
}

#[test]
fn optional_provider_outside_a_same_named_cycle_survives_reinstall() {
    for suffix_length in [20, 1000] {
        if let Some(bundle) = read_v11_bundle_path() {
            check_same_named_cycle_provider(Some(&bundle), "v9", suffix_length);
        }
        check_same_named_cycle_provider(None, "v13", suffix_length);
    }
}

fn check_same_named_cycle_provider(bundle: Option<&OsStr>, format: &str, suffix_length: usize) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name":"cycle-source", "version":"1.0.0", "peerDependencies":{"cycle-middle":"^1"}}),
            json!({"name":"cycle-source", "version":"2.0.0"}),
            json!({"name":"cycle-middle", "version":"1.0.0", "peerDependencies":{"cycle-bridge":"^1"}}),
            json!({"name":"cycle-middle", "version":"2.0.0"}),
            json!({"name":"cycle-bridge", "version":"1.0.0", "peerDependencies":{"cycle-source":"*"}, "peerDependenciesMeta":{"cycle-source":{"optional":true}}}),
            json!({"name":"cycle-bridge", "version":"2.0.0"}),
        ],
    );
    fixture.append_workspace_yaml(&format!(
        "autoInstallPeers: true\nresolvePeersFromWorkspaceRoot: false\ndedupeInjectedDeps: false\npeersSuffixMaxLength: {suffix_length}\nlockfile:\n  format: {format}\n",
    ));
    fixture.project("a", "app", ManifestDeps::default());
    fixture.project("shared", "shared", ManifestDeps::default());
    let manifest = |name, dependencies| {
        json!({
            "name":name, "version":"1.0.0", "dependencies":dependencies,
            "dependenciesMeta":{"shared":{"injected":true}},
        })
    };
    fs::write(
        fixture.workspace.join("package.json"),
        manifest(
            "root",
            json!({
                "cycle-source":"2.0.0", "cycle-bridge":"2.0.0", "shared":"workspace:*",
            }),
        )
        .to_string(),
    )
    .unwrap();
    fs::write(
        fixture.workspace.join("packages/a/package.json"),
        manifest(
            "app",
            json!({
                "cycle-source":"1.0.0", "shared":"workspace:*",
            }),
        )
        .to_string(),
    )
    .unwrap();
    fs::write(
        fixture.workspace.join("packages/shared/package.json"),
        json!({
            "name":"shared", "version":"1.0.0", "peerDependencies":{"cycle-middle":"^1"},
        })
        .to_string(),
    )
    .unwrap();
    install_lockfile(&fixture, bundle);
    let fresh = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    let middle = "cycle-middle".parse().unwrap();
    let mut provider = fresh.importers["packages/shared"].dependencies.as_ref().unwrap()[&middle]
        .version
        .resolved_key(&middle)
        .unwrap();
    let mut source = None;
    for alias in ["cycle-bridge", "cycle-source"] {
        let alias = alias.parse().unwrap();
        let snapshot = &fresh.snapshots.as_ref().unwrap()[&provider];
        let Some(edge) = snapshot.dependencies
            .as_ref()
            .and_then(|deps| deps.get(&alias))
            .or_else(|| snapshot.optional_dependencies.as_ref()?.get(&alias))
        else {
            break;
        };
        provider = edge.resolve(&alias).unwrap();
        source = Some(provider.without_peer().to_string());
    }
    // Only other projects install `cycle-source`. pnpm v11 binds the
    // optional peer to one of them, pnpm leaves it unbound.
    let expected_source =
        if bundle.is_some() { "cycle-source@2.0.0" } else { "cycle-bridge@1.0.0" };
    assert_eq!(source.as_deref(), Some(expected_source), "{bundle:?}, {format}, {suffix_length}");
    install_lockfile(&fixture, bundle);
    let reused = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    assert_eq!(fresh, reused, "{bundle:?}, {format}, {suffix_length}");
}

#[test]
fn reinstall_keeps_injected_peer_dependency_classification() {
    for suffix_length in [20, 1000] {
        check_injected_children_owner(None, "v13", suffix_length);
        if let Some(bundle) = read_v11_bundle_path() {
            check_injected_children_owner(Some(&bundle), "v9", suffix_length);
        }
    }
}

fn check_injected_children_owner(bundle: Option<&OsStr>, format: &str, suffix_length: usize) {
    let registry_dir = tempfile::tempdir().unwrap();
    let manifests = [
        json!({ "name": "p1", "version": "1.0.0", "dependencies": { "p3": "^1.0.0" } }),
        json!({ "name": "p1", "version": "2.0.0", "peerDependencies": { "p2": "^1.0.0" } }),
        json!({ "name": "p2", "version": "1.0.0" }),
        json!({ "name": "p2", "version": "2.0.0" }),
        json!({ "name": "p3", "version": "1.0.0", "peerDependencies": { "p4": "^2.0.0" }, "peerDependenciesMeta": { "p4": { "optional": true } } }),
        json!({ "name": "p3", "version": "2.0.0", "dependencies": { "p4": "^2.0.0" } }),
        json!({ "name": "p4", "version": "2.0.0", "dependencies": { "p2": "^1.0.0" }, "peerDependencies": { "p2": "^1.0.0" } }),
    ];
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(registry_dir.path(), manifests);
    fixture.append_workspace_yaml(&format!("autoInstallPeers: false\nresolvePeersFromWorkspaceRoot: false\ndedupeInjectedDeps: false\nautoDedupe: false\npeersSuffixMaxLength: {suffix_length}\nlockfile:\n  format: {format}\n"));
    fixture.write_root_manifest("root", ManifestDeps::default());
    fixture.project("a", "app", ManifestDeps::default());
    fixture.project("shared", "shared", ManifestDeps::default());
    for (dir, manifest) in [
        (
            ".",
            json!({ "name": "root", "dependencies": { "p2": "^2.0.0", "shared": "workspace:*" }, "dependenciesMeta": { "shared": { "injected": true } } }),
        ),
        (
            "packages/a",
            json!({ "name": "app", "dependencies": { "p1": "^2.0.0", "p3": "^2.0.0", "shared": "workspace:*" }, "dependenciesMeta": { "shared": { "injected": true } } }),
        ),
        (
            "packages/shared",
            json!({ "name": "shared", "version": "1.0.0", "dependencies": { "p1": "^1.0.0" }, "peerDependencies": { "p3": "^2.0.0" } }),
        ),
    ] {
        fs::write(fixture.workspace.join(dir).join("package.json"), manifest.to_string()).unwrap();
    }
    install_lockfile(&fixture, bundle);
    let fresh = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    install_lockfile(&fixture, bundle);
    let reused = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
    dbg!(&fresh, &reused);
    assert_eq!(fresh, reused, "{bundle:?}, {format}, {suffix_length}");
}

pub(super) fn normalize_registry_origin(
    mut lockfile: Lockfile,
    fixture: &WorkspaceFixture,
) -> Lockfile {
    for package in lockfile.packages.iter_mut().flat_map(|packages| packages.values_mut()) {
        if let LockfileResolution::Tarball(resolution) = &mut package.resolution {
            resolution.tarball = resolution.tarball.replace(
                fixture.registry.mock_instance.server_url(),
                "https://registry.example.test/",
            );
        }
    }
    lockfile
}

/// Normalize format-specific header fields alongside registry origin so a
/// pnpm v11 lockfile (`9.0`) and a v13 lockfile (`13.0`) compare on their
/// resolved graph.
pub(super) fn normalize_for_v11_comparison(
    lockfile: Lockfile,
    fixture: &WorkspaceFixture,
) -> Lockfile {
    let mut normalized = normalize_registry_origin(lockfile, fixture);
    normalized.lockfile_version = pnpm_lockfile::LockfileFormat::V9.version();
    if let Some(settings) = &mut normalized.settings {
        settings.resolution = pnpm_lockfile::ResolutionSettings::default();
    }
    normalized
}
