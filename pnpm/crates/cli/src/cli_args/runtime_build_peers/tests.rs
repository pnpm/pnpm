use super::{
    add_node_peers_to_approved_builds,
    plan_node_peers_for_project_runtime,
};
use pnpm_config::Config;
use pretty_assertions::assert_eq;
use serde_json::{
    Value,
    json,
};
use std::{
    fs,
    path::Path,
};

fn write_project(dir: &Path, name: &str, node: Option<&str>) {
    let project = dir.join(name);
    fs::create_dir_all(&project).unwrap();
    let mut manifest = json!({ "name": name });
    if let Some(version) = node {
        manifest["devEngines"] =
            json!({ "runtime": { "name": "node", "version": version, "onFail": "download" } });
    }
    fs::write(project.join("package.json"), manifest.to_string()).unwrap();
}

fn workspace(projects: &[(&str, Option<&str>)], yaml: &str) -> (tempfile::TempDir, Config) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("pnpm-workspace.yaml"), format!("packages:\n  - app-*\n{yaml}"))
        .unwrap();
    fs::write(dir.path().join("package.json"), json!({ "name": "root" }).to_string()).unwrap();
    for (name, node) in projects {
        write_project(dir.path(), name, *node);
    }
    install_gyp_package(dir.path(), "native-dep");
    let config = Config {
        modules_dir: dir.path().join("node_modules"),
        install_state_dir: dir.path().join("node_modules/.pnpm"),
        workspace_dir: Some(dir.path().to_path_buf()),
        workspace_package_patterns: Some(vec!["app-*".to_string()]),
        ..Config::default()
    };
    (dir, config)
}

/// Lay out `name@1.0.0` as an isolated install into `dir` leaves it, and
/// record it in the current lockfile.
fn install_package(dir: &Path, name: &str) {
    let install_state_dir = dir.join("node_modules/.pnpm");
    let package_dir = install_state_dir.join(format!("{name}@1.0.0/node_modules/{name}"));
    fs::create_dir_all(&package_dir).unwrap();
    let lockfile_path = install_state_dir.join("lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path)
        .unwrap_or_else(|_| {
            "lockfileVersion: '9.0'\nimporters:\n  .: {}\npackages:\nsnapshots:\n".to_string()
        });
    let lockfile = lockfile.replace(
        "snapshots:\n",
        &format!("  {name}@1.0.0:\n    resolution: {{integrity: sha512-AAAA}}\nsnapshots:\n"),
    );
    fs::write(lockfile_path, format!("{lockfile}  {name}@1.0.0: {{}}\n")).unwrap();
}

fn install_gyp_package(dir: &Path, name: &str) {
    install_package(dir, name);
    let package_dir = dir.join(format!("node_modules/.pnpm/{name}@1.0.0/node_modules/{name}"));
    fs::write(package_dir.join("binding.gyp"), "{}").unwrap();
}

fn workspace_yaml(dir: &Path) -> Value {
    let text = fs::read_to_string(dir.join("pnpm-workspace.yaml")).unwrap();
    serde_saphyr::from_str(&text).unwrap()
}

#[test]
fn approving_a_build_in_a_workspace_with_two_node_versions_adds_an_optional_node_peer() {
    let (dir, mut config) = workspace(&[("app-a", Some("22.0.0")), ("app-b", Some("24.0.0"))], "");

    let added = add_node_peers_to_approved_builds(&config, dir.path(), ["native-dep"]).unwrap();
    added.apply_to(&mut config);

    let yaml = workspace_yaml(dir.path());
    assert_eq!(
        yaml["packageExtensions"],
        json!({
            "native-dep": {
                "peerDependenciesMeta": { "node": { "optional": true } },
                "peerDependencies": { "node": "*" },
            },
        }),
    );
    assert_eq!(yaml["projectScopedOptionalPeers"], json!(true));
    assert!(config.project_scoped_optional_peers);
    let extension = &config.package_extensions.as_ref().unwrap()["native-dep"];
    assert_eq!(extension.peer_dependencies.as_ref().unwrap()["node"], "*");
}

#[test]
fn a_project_on_the_system_node_counts_as_another_node_version() {
    let (dir, config) = workspace(&[("app-a", Some("24.0.0")), ("app-b", None)], "");

    add_node_peers_to_approved_builds(&config, dir.path(), ["native-dep@1.0.0"]).map(drop).unwrap();

    let yaml = workspace_yaml(dir.path());
    assert_eq!(yaml["packageExtensions"]["native-dep"]["peerDependencies"]["node"], "*");
}

fn pin_root_runtime(dir: &Path, version: &str) {
    fs::write(
        dir.join("package.json"),
        json!({
            "name": "root",
            "devEngines": { "runtime": { "name": "node", "version": version, "onFail": "download" } },
        })
        .to_string(),
    )
    .unwrap();
}

#[test]
fn a_project_without_a_node_version_uses_the_one_of_the_root() {
    let (dir, config) = workspace(&[("app-a", None), ("app-b", None)], "");
    pin_root_runtime(dir.path(), "24.0.0");
    let before = fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap();

    add_node_peers_to_approved_builds(&config, dir.path(), ["native-dep"]).map(drop).unwrap();

    assert_eq!(fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap(), before);
}

#[test]
fn project_scoped_optional_peers_is_left_alone_when_no_project_uses_the_system_node() {
    let (dir, config) = workspace(&[("app-a", Some("22.0.0")), ("app-b", None)], "");
    pin_root_runtime(dir.path(), "24.0.0");

    add_node_peers_to_approved_builds(&config, dir.path(), ["native-dep"]).map(drop).unwrap();

    let yaml = workspace_yaml(dir.path());
    assert_eq!(yaml["packageExtensions"]["native-dep"]["peerDependencies"]["node"], "*");
    assert_eq!(yaml.get("projectScopedOptionalPeers"), None);
}

#[test]
fn approving_a_build_in_a_workspace_with_one_node_version_writes_nothing() {
    let (dir, config) = workspace(&[("app-a", Some("24.0.0")), ("app-b", Some("24.0.0"))], "");
    let before = fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap();

    // The root project has no runtime, but every project shares one here.
    fs::write(
        dir.path().join("package.json"),
        json!({
            "name": "root",
            "devEngines": { "runtime": { "name": "node", "version": "24.0.0", "onFail": "download" } },
        })
        .to_string(),
    )
    .unwrap();
    add_node_peers_to_approved_builds(&config, dir.path(), ["native-dep"]).map(drop).unwrap();

    assert_eq!(fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap(), before);
}

#[test]
fn a_package_without_a_binding_gyp_gets_no_peer() {
    let (dir, config) = workspace(&[("app-a", Some("22.0.0")), ("app-b", Some("24.0.0"))], "");
    install_package(dir.path(), "script-dep");

    add_node_peers_to_approved_builds(
        &config,
        dir.path(),
        ["script-dep", "native-dep", "not-installed-dep"],
    )
    .map(drop)
    .unwrap();

    let yaml = workspace_yaml(dir.path());
    let extensions = yaml["packageExtensions"].as_object().unwrap();
    assert_eq!(extensions.keys().collect::<Vec<_>>(), ["native-dep"]);
}

#[test]
fn an_approval_of_several_versions_covers_the_installed_one() {
    let (dir, config) = workspace(&[("app-a", Some("22.0.0")), ("app-b", Some("24.0.0"))], "");

    add_node_peers_to_approved_builds(&config, dir.path(), ["native-dep@1.0.0 || 2.0.0"])
        .map(drop)
        .unwrap();

    let yaml = workspace_yaml(dir.path());
    assert_eq!(yaml["packageExtensions"]["native-dep"]["peerDependencies"]["node"], "*");
}

#[test]
fn an_approval_of_another_version_gets_no_peer() {
    let (dir, config) = workspace(&[("app-a", Some("22.0.0")), ("app-b", Some("24.0.0"))], "");
    let before = fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap();

    add_node_peers_to_approved_builds(&config, dir.path(), ["native-dep@2.0.0"]).map(drop).unwrap();

    assert_eq!(fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap(), before);
}

#[test]
fn a_node_dependency_wins_over_the_engine_runtime_of_a_project() {
    let (dir, config) = workspace(&[("app-a", Some("22.0.0")), ("app-b", Some("24.0.0"))], "");
    pin_root_runtime(dir.path(), "24.0.0");
    fs::write(
        dir.path().join("app-a/package.json"),
        json!({
            "name": "app-a",
            "devEngines": { "runtime": { "name": "node", "version": "22.0.0", "onFail": "download" } },
            "devDependencies": { "node": "runtime:24.0.0" },
        })
        .to_string(),
    )
    .unwrap();
    let before = fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap();

    add_node_peers_to_approved_builds(&config, dir.path(), ["native-dep"]).map(drop).unwrap();

    assert_eq!(fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap(), before);
}

#[test]
fn an_existing_node_peer_extension_is_kept() {
    let (dir, mut config) = workspace(
        &[("app-a", Some("22.0.0")), ("app-b", Some("24.0.0"))],
        "projectScopedOptionalPeers: true\npackageExtensions:\n  native-dep@1:\n    peerDependencies:\n      node: '>=22'\n",
    );
    config.project_scoped_optional_peers = true;
    config.package_extensions = Some(
        serde_json::from_value(
            json!({ "native-dep@1": { "peerDependencies": { "node": ">=22" } } }),
        )
        .unwrap(),
    );
    let before = fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap();

    add_node_peers_to_approved_builds(&config, dir.path(), ["native-dep"]).map(drop).unwrap();

    assert_eq!(fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap(), before);
}

#[test]
fn switching_a_project_to_another_node_version_adds_the_peer_to_every_approved_build() {
    let (dir, mut config) = workspace(&[("app-a", Some("24.0.0")), ("app-b", Some("24.0.0"))], "");
    fs::write(
        dir.path().join("package.json"),
        json!({
            "name": "root",
            "devEngines": { "runtime": { "name": "node", "version": "24.0.0", "onFail": "download" } },
        })
        .to_string(),
    )
    .unwrap();
    config.allow_builds.insert("native-dep".to_string(), true);
    config.allow_builds.insert("denied-dep".to_string(), false);

    let unchanged = plan_node_peers_for_project_runtime(
        &config,
        dir.path(),
        &dir.path().join("app-a"),
        "24.0.0",
    )
    .unwrap();
    unchanged.apply_to(&mut config);
    assert_eq!(config.package_extensions, None);

    let peers =
        plan_node_peers_for_project_runtime(&config, dir.path(), &dir.path().join("app-a"), "22")
            .unwrap();
    peers.apply_to(&mut config);
    assert!(config.package_extensions.unwrap().contains_key("native-dep"));
    assert_eq!(workspace_yaml(dir.path()).get("packageExtensions"), None);
    peers.save(dir.path()).unwrap();

    let yaml = workspace_yaml(dir.path());
    assert_eq!(yaml["packageExtensions"]["native-dep"]["peerDependencies"]["node"], "*");
    assert_eq!(yaml["packageExtensions"].get("denied-dep"), None);
}

#[test]
fn a_project_outside_a_workspace_gets_no_peer() {
    let (dir, mut config) = workspace(&[("app-a", Some("22.0.0")), ("app-b", Some("24.0.0"))], "");
    config.workspace_dir = None;
    let before = fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap();

    add_node_peers_to_approved_builds(&config, dir.path(), ["native-dep"]).map(drop).unwrap();

    assert_eq!(fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).unwrap(), before);
}
