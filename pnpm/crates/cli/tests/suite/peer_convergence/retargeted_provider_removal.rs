use super::moving_providers::{
    install_lockfile,
    registry_from_manifests,
};
use crate::_utils::{
    ManifestDeps,
    WorkspaceFixture,
};
use pnpm_lockfile::Lockfile;
use serde_json::json;
use std::fs;

#[test]
fn removing_a_retargeted_provider_keeps_injected_transitive_peers() {
    check_removal("v9");
    check_removal("v13");
}

fn check_removal(format: &str) {
    let registry_dir = tempfile::tempdir().unwrap();
    let mut fixture = WorkspaceFixture::new();
    fixture.registry.mock_instance = registry_from_manifests(
        registry_dir.path(),
        [
            json!({"name":"provider", "version":"1.0.0", "dependencies":{"consumer":"^1.0.0"}}),
            json!({"name":"provider", "version":"2.0.0"}),
            json!({"name":"consumer", "version":"1.0.0", "peerDependencies":{"provider":"^2.0.0"}}),
            json!({"name":"consumer", "version":"2.0.0"}),
        ],
    );
    fixture.append_workspace_yaml(&format!("autoInstallPeers: false\nresolvePeersFromWorkspaceRoot: false\ndedupePeers: false\ndedupeInjectedDeps: false\ndedupePeerDependents: true\nlockfile:\n  format: {format}\n"));
    fixture.project(
        "shared",
        "shared",
        ManifestDeps { prod: &[("consumer", "^1.0.0")], ..Default::default() },
    );
    let mut root = json!({"name":"root", "version":"1.0.0", "dependencies":{"provider":"^2.0.0", "shared":"workspace:*"}, "dependenciesMeta":{"shared":{"injected":true}}});
    let path = fixture.workspace.join("package.json");
    fs::write(&path, root.to_string()).unwrap();
    install_lockfile(&fixture);
    for step in 0..3 {
        match step {
            0 => root["dependencies"]["provider"] = json!("^1.0.0"),
            1 => root["dependencies"]["consumer"] = json!("^1.0.0"),
            _ => {
                root["dependencies"]
                    .as_object_mut()
                    .unwrap()
                    .remove("provider");
            }
        }
        fs::write(&path, root.to_string()).unwrap();
        install_lockfile(&fixture);
        let changed = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
        install_lockfile(&fixture);
        let reused = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
        dbg!(&changed, &reused);
        assert_eq!(changed, reused);
        if step == 2 {
            let snapshots = changed.snapshots.as_ref().unwrap();
            let provider_name = "provider".parse().unwrap();
            dbg!(snapshots);
            assert!(
                snapshots
                    .keys()
                    .all(|path| path.without_peer().name != provider_name),
            );
        }
    }
}
