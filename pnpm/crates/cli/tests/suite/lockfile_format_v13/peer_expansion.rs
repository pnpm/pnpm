use super::install_and_read_lockfile;
use crate::_utils::{
    ManifestDeps,
    WorkspaceFixture,
    read_manifest,
    resolve_node_modules_package,
    set_version,
    write_manifest_value,
    write_project_manifest,
};
use pnpm_lockfile::LockfileFormat;
use serde_json::json;
use std::fs;

#[test]
fn shared_providers_round_trip_in_fresh_and_converted_lockfiles() {
    for first_peer in ["base", "adapter"] {
        let existing = shared_providers(first_peer);
        let original = install_and_read_lockfile(&existing.workspace);
        for fixture in [existing, shared_providers(first_peer)] {
            fixture.append_workspace_yaml("lockfile:\n  format: v13\n");
            let restored = install_and_read_lockfile(&fixture.workspace);
            assert_eq!(restored.lockfile_version, LockfileFormat::V13.version());
            dbg!(&restored.importers, &original.importers);
            assert_eq!(restored.importers, original.importers);
            dbg!(&restored.snapshots, &original.snapshots);
            assert_eq!(restored.snapshots, original.snapshots);
            fixture.run(["install", "--offline", "--frozen-lockfile"]);
            assert_installed_base_versions(&fixture, first_peer);
        }
    }
}

fn assert_installed_base_versions(fixture: &WorkspaceFixture, first_peer: &str) {
    let chain: &[&str] = if first_peer == "adapter" {
        &["top", "layer-11", "layer-0", "adapter", "base"]
    } else {
        &["top", "layer-11", "layer-0", "base"]
    };
    for (host, expected) in [("host-1", "1.0.0"), ("host-2", "2.0.0")] {
        let mut dir = fixture.workspace.join("packages").join(host);
        for name in chain {
            let linked = resolve_node_modules_package(&dir, name)
                .unwrap_or_else(|| panic!("missing {name} from {}", dir.display()));
            dir = fs::canonicalize(linked).unwrap();
        }
        assert_eq!(read_manifest(&dir)["version"], expected, "{host}");
    }
}

fn shared_providers(first_peer: &str) -> WorkspaceFixture {
    let fixture = WorkspaceFixture::new();
    fixture.write_root_manifest("root", ManifestDeps::default());
    let mut deps = json!({});
    let mut peers = json!({first_peer: "*"});
    if first_peer == "adapter" {
        write_project_manifest(
            &fixture.workspace.join("adapter"),
            "adapter",
            ManifestDeps { peer: &[("base", "*")], ..Default::default() },
        );
        deps["adapter"] = json!("file:../../adapter");
    }

    // Each layer depends on all earlier ones. Expanding every path doubles
    // the size at every step, even when a single provider identifies the host.
    for level in 0..12 {
        let name = format!("layer-{level}");
        let dir = fixture.workspace.join(&name);
        fs::create_dir(&dir).unwrap();
        write_manifest_value(
            &dir,
            &json!({
                "name": name, "version": "1.0.0", "peerDependencies": peers,
            }),
        );
        deps[&name] = json!(format!("file:../../{name}"));
        peers[&name] = json!("*");
    }
    write_project_manifest(
        &fixture.workspace.join("top"),
        "top",
        ManifestDeps { peer: &[(first_peer, "*"), ("layer-11", "*")], ..Default::default() },
    );
    deps["top"] = json!("file:../../top");
    for major in [1, 2] {
        let base = fixture.workspace.join(format!("base-{major}"));
        write_project_manifest(&base, "base", ManifestDeps::default());
        set_version(&base, &format!("{major}.0.0"));
        deps["base"] = json!(format!("file:../../base-{major}"));
        let name = format!("host-{major}");
        let host = fixture.workspace.join("packages").join(&name);
        fs::create_dir_all(&host).unwrap();
        write_manifest_value(&host, &json!({"name": name, "dependencies": deps}));
    }
    fixture
}
