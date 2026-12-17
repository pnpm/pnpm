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

#[test]
fn aliased_package_retains_a_different_version_of_its_own_name_as_a_peer() {
    for (format, dedupe, suffix_length) in ["v9", "v13"]
        .into_iter()
        .flat_map(|format| [false, true].map(move |dedupe| (format, dedupe)))
        .flat_map(|(format, dedupe)| {
            [1, 1000].map(move |suffix_length| (format, dedupe, suffix_length))
        })
    {
        let registry_dir = tempfile::tempdir().unwrap();
        let mut fixture = WorkspaceFixture::new();
        fixture.registry.mock_instance = registry_from_manifests(
            registry_dir.path(),
            [
                json!({"name":"provider","version":"1.0.0"}),
                json!({"name":"provider","version":"2.0.0","dependencies":{"consumer":"1.0.0"}}),
                json!({"name":"provider","version":"3.0.0"}),
                json!({"name":"consumer","version":"1.0.0","peerDependencies":{"provider":"*"}}),
            ],
        );
        fixture.append_workspace_yaml(&format!(
            "autoInstallPeers: false\ndedupePeerDependents: {dedupe}\npeersSuffixMaxLength: {suffix_length}\nlockfile:\n  format: {format}\n",
        ));

        fixture.write_root_manifest(
            "root",
            ManifestDeps {
                prod: &[("aliased", "npm:provider@2.0.0"), ("provider", "1.0.0")],
                ..Default::default()
            },
        );
        fixture.project(
            "app",
            "app",
            ManifestDeps {
                prod: &[("aliased", "npm:provider@2.0.0"), ("provider", "3.0.0")],
                ..Default::default()
            },
        );
        install_lockfile(&fixture);
        let lockfile = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
        for (importer, version) in [(".", "1.0.0"), ("packages/app", "3.0.0")] {
            let direct = lockfile.importers[importer].dependencies.as_ref().unwrap();
            let alias = "aliased".parse().unwrap();
            let key = direct[&alias].version.resolved_key(&alias).unwrap();
            let providers = pnpm_lockfile::BoundProviders::of_snapshot((&lockfile).into(), &key);
            assert!(!providers.is_hashed(), "{key}");
            assert!(providers.binds(&format!("provider@{version}").parse().unwrap()));
            assert!(!providers.binds(&"provider@2.0.0".parse().unwrap()));
            let snapshots = lockfile.snapshots.as_ref().unwrap();
            let consumer = "consumer".parse().unwrap();
            let consumer_key = snapshots[&key].dependencies.as_ref().unwrap()[&consumer]
                .resolve(&consumer)
                .unwrap();
            assert_eq!(
                snapshots[&consumer_key].dependencies.as_ref().unwrap()
                    [&"provider".parse().unwrap()]
                    .to_string(),
                version,
                "{format} {dedupe} {suffix_length} {importer}",
            );
        }
        install_lockfile(&fixture);
        let reused = Lockfile::load_wanted_from_dir(&fixture.workspace).unwrap().unwrap();
        dbg!(&lockfile, &reused);
        assert_eq!(lockfile, reused, "{format} {dedupe} {suffix_length}");
    }
}
