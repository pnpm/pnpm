use super::{
    moving_providers::{
        install_lockfile,
        registry_from_manifests,
    },
    new_project_pins::peer_provider_version,
};
use crate::_utils::{
    ManifestDeps,
    WorkspaceFixture,
};
use pnpm_lockfile::Lockfile;
use serde_json::json;
use std::fs;

/// Only other projects install `provider`, so the optional peers stay unbound.
#[test]
fn patched_packages_keep_optional_peers_unbound() {
    for suffix_length in [1, 1000] {
        let registry_dir = tempfile::tempdir().unwrap();
        let mut fixture = WorkspaceFixture::new();
        fixture.registry.mock_instance = registry_from_manifests(
            registry_dir.path(),
            [
                json!({"name":"consumer","version":"1.0.0","peerDependencies":{"provider":"*"},"peerDependenciesMeta":{"provider":{"optional":true}}}),
                json!({"name":"receiver","version":"1.0.0","peerDependencies":{"provider":"*"},"peerDependenciesMeta":{"provider":{"optional":true}}}),
                json!({"name":"provider","version":"1.0.0"}),
                json!({"name":"provider","version":"2.0.0"}),
            ],
        );
        fs::write(fixture.workspace.join("consumer.patch"), crate::patch::MARKER_PATCH).unwrap();
        fixture.append_workspace_yaml(&format!(
                    "autoInstallPeers: true\nresolvePeersFromWorkspaceRoot: false\npeersSuffixMaxLength: {suffix_length}\npatchedDependencies:\n  consumer@1.0.0: consumer.patch\n",
                ),
            );
        fixture.write_root_manifest("root", ManifestDeps::default());
        fixture.project(
            "app",
            "app",
            ManifestDeps { prod: &[("consumer", "1.0.0")], ..Default::default() },
        );
        fixture.project(
            "first",
            "first",
            ManifestDeps { prod: &[("provider", "1.0.0")], ..Default::default() },
        );
        install_lockfile(&fixture);
        let initial = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
        assert_eq!(peer_provider_version(&initial, "packages/app", "consumer"), None);
        fixture.project(
            "second",
            "second",
            ManifestDeps { prod: &[("provider", "2.0.0")], ..Default::default() },
        );
        install_lockfile(&fixture);
        fixture.project(
            "new",
            "new",
            ManifestDeps { prod: &[("receiver", "1.0.0")], ..Default::default() },
        );
        install_lockfile(&fixture);
        let changed = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
        assert_eq!(
            peer_provider_version(&changed, "packages/app", "consumer"),
            None,
            "suffix={suffix_length}",
        );
        install_lockfile(&fixture);
        let reused = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
        dbg!(&changed, &reused);
        assert_eq!(changed, reused);

        assert_eq!(peer_provider_version(&changed, "packages/new", "receiver"), None);
    }
}
