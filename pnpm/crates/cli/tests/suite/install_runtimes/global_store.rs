//! A project-local install places runtimes in the global virtual store.

use super::{
    assert_runtimes_shared,
    command,
    mock_node_release,
    prepare_workspace,
    runtime_fixture,
    write_runtime_lockfile,
    write_runtime_manifest,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_graph_hasher::{
    host_arch,
    host_platform,
};
use pnpm_testing_utils_registry::fixtures::tarball_with_manifest;
use serde_json::json;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};

#[test]
fn projects_share_one_copy_of_a_runtime() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    let fixtures = [runtime_fixture(&mut server, "node", "22.0.0", host_platform(), host_arch())];
    write_runtime_manifest(&workspace, &fixtures);
    write_runtime_lockfile(&workspace, &fixtures);
    let other = root.path().join("other");
    fs::create_dir(&other).unwrap();
    for file in ["pnpm-workspace.yaml", "package.json", "pnpm-lock.yaml"] {
        fs::copy(workspace.join(file), other.join(file)).unwrap();
    }
    let local_copy = workspace.join("node_modules/.pnpm/node@runtime+22.0.0/node_modules/node");
    fs::create_dir_all(&local_copy).unwrap();

    for project in [&workspace, &other] {
        command(project)
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .success();
        assert_runtimes_shared(&root, project, &fixtures);
    }

    let runtime = |project: &Path| {
        project
            .join("node_modules/.pnpm-tools/node")
            .canonicalize()
            .unwrap()
    };
    assert_eq!(runtime(&workspace), runtime(&other));
    fixtures[0].archive_mock.assert();
    let local_runtimes: Vec<_> = fs::read_dir(workspace.join("node_modules/.pnpm"))
        .unwrap()
        .map(Result::unwrap)
        .map(|entry| entry.file_name())
        .filter(|name| name.to_string_lossy().starts_with("node@runtime"))
        .collect();
    assert!(
        local_runtimes.is_empty(),
        "project-local runtime copies were kept: {local_runtimes:?}",
    );
}

/// A project whose dependency pins a runtime, installed.
struct PinnedRuntime {
    root: tempfile::TempDir,
    workspace: PathBuf,
    /// The runtime's directory, which the dependency's slot links.
    runtime: PathBuf,
    _server: mockito::ServerGuard,
    _mocks: [mockito::Mock; 3],
}

fn install_a_dependency_that_pins_a_runtime(extra_yaml: &str) -> PinnedRuntime {
    let root = tempfile::tempdir().unwrap();
    let mut server = mockito::Server::new();
    let version = "22.19.0-rc.1";
    let mocks = mock_node_release(&mut server, version);
    let workspace = prepare_workspace(
        &root,
        &format!("nodeDownloadMirrors:\n  rc: '{}/'\n{extra_yaml}", server.url()),
    );
    // A tarball, not a directory: a directory dependency is re-imported by
    // every install, which would hide what a repeat install skips.
    let manifest = json!({
        "name": "dependency",
        "version": "1.0.0",
        "engines": {
            "runtime": { "name": "node", "version": version, "onFail": "download" },
        },
    });
    fs::write(workspace.join("dependency.tgz"), tarball_with_manifest(&manifest)).unwrap();
    fs::write(
        workspace.join("package.json"),
        json!({ "dependencies": { "dependency": "file:dependency.tgz" } }).to_string(),
    )
    .unwrap();
    command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let dependency_slot = workspace
        .join("node_modules/dependency")
        .canonicalize()
        .unwrap();
    let runtime = dependency_slot
        .parent()
        .unwrap()
        .join("node")
        .canonicalize()
        .unwrap();
    let links = root
        .path()
        .join("store")
        .canonicalize()
        .unwrap();
    dbg!(&runtime, &links);
    assert!(runtime.starts_with(&links), "the pinned runtime is not in the store");
    PinnedRuntime { root, workspace, runtime, _server: server, _mocks: mocks }
}

#[test]
fn store_prune_keeps_a_runtime_that_a_dependency_pins() {
    let pinned = install_a_dependency_that_pins_a_runtime("");

    command(&pinned.workspace)
        .with_args(["store", "prune"])
        .assert()
        .success();

    assert!(
        pinned.runtime.join("package.json").is_file(),
        "store prune removed the pinned runtime",
    );
}

#[test]
fn a_frozen_repeat_install_restores_a_runtime_that_a_dependency_pins() {
    let pinned = install_a_dependency_that_pins_a_runtime("");
    let slot = pinned.runtime
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    fs::remove_dir_all(slot).unwrap();

    command(&pinned.workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    assert!(
        pinned.runtime.join("package.json").is_file(),
        "the repeat install left the pinned runtime missing",
    );
    drop(pinned.root);
}

/// The up-to-date check of a frozen install skips materialization, which
/// reports no `pnpm:stats`.
#[test]
fn a_frozen_repeat_install_is_up_to_date_until_the_runtime_is_gone() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    let fixtures = [runtime_fixture(&mut server, "node", "22.0.0", host_platform(), host_arch())];
    write_runtime_manifest(&workspace, &fixtures);
    write_runtime_lockfile(&workspace, &fixtures);
    let materializes = || {
        let output = command(&workspace)
            .with_args(["install", "--frozen-lockfile", "--offline", "--reporter=ndjson"])
            .assert()
            .success();
        let output = output.get_output();
        let events = [&output.stdout, &output.stderr].map(|stream| String::from_utf8_lossy(stream));
        events
            .iter()
            .any(|events| events.contains(r#""name":"pnpm:stats""#))
    };
    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    assert!(!materializes(), "an intact tree was materialized again");

    let runtime = workspace
        .join("node_modules/.pnpm-tools/node")
        .canonicalize()
        .unwrap();
    fs::remove_dir_all(
        runtime
            .parent()
            .unwrap()
            .parent()
            .unwrap(),
    )
    .unwrap();
    assert!(materializes(), "a missing runtime was not restored");
    assert_runtimes_shared(&root, &workspace, &fixtures);
}

#[test]
fn list_reports_the_runtime_in_the_global_virtual_store() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "");
    let mut server = mockito::Server::new();
    let fixtures = [runtime_fixture(&mut server, "node", "22.0.0", host_platform(), host_arch())];
    write_runtime_manifest(&workspace, &fixtures);
    write_runtime_lockfile(&workspace, &fixtures);
    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let output = command(&workspace)
        .with_args(["list", "--parseable"])
        .assert()
        .success();
    let listed = String::from_utf8_lossy(&output.get_output().stdout).into_owned();
    let runtime = dunce::canonicalize(workspace.join("node_modules/.pnpm-tools/node")).unwrap();
    let is_listed = listed
        .lines()
        .map(dunce::canonicalize)
        .any(|listed_dir| listed_dir.is_ok_and(|listed_dir| listed_dir == runtime));
    let runtime = runtime.display();
    assert!(is_listed, "{runtime} is not listed in:\n{listed}");
}

#[test]
fn list_reports_the_runtime_a_workspace_project_pins() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "packages:\n  - packages/*\n");
    // One server each: a fixture's archive URL names only the platform.
    let mut root_server = mockito::Server::new();
    let mut app_server = mockito::Server::new();
    let root_runtime =
        runtime_fixture(&mut root_server, "node", "22.0.0", host_platform(), host_arch());
    let app_runtime =
        runtime_fixture(&mut app_server, "node", "24.0.0", host_platform(), host_arch());
    let app = workspace.join("packages/app");
    fs::create_dir_all(&app).unwrap();
    let pin = |fixture: &super::RuntimeFixture| format!("runtime:{}", fixture.version);
    fs::write(
        workspace.join("package.json"),
        json!({ "dependencies": { "node": pin(&root_runtime) } }).to_string(),
    )
    .unwrap();
    fs::write(
        app.join("package.json"),
        json!({ "name": "app", "dependencies": { "node": pin(&app_runtime) } }).to_string(),
    )
    .unwrap();
    let importer = |fixture: &super::RuntimeFixture| json!({ "dependencies": { "node": { "specifier": pin(fixture), "version": pin(fixture) } } });
    let package = |fixture: &super::RuntimeFixture| json!({ "hasBin": true, "resolution": fixture.resolution, "version": fixture.version });
    let lockfile = json!({
        "lockfileVersion": "9.0",
        "settings": {
            "addMissingPeerTypes": true,
            "autoDedupe": true,
            "autoInstallPeers": true,
            "dedupeInjectedDeps": true,
            "excludeLinksFromLockfile": false,
            "linkWorkspacePackages": false,
        },
        "importers": { ".": importer(&root_runtime), "packages/app": importer(&app_runtime) },
        "packages": {
            "node@runtime:22.0.0": package(&root_runtime),
            "node@runtime:24.0.0": package(&app_runtime),
        },
        "snapshots": { "node@runtime:22.0.0": {}, "node@runtime:24.0.0": {} },
    });
    fs::write(workspace.join("pnpm-lock.yaml"), serde_saphyr::to_string(&lockfile).unwrap())
        .unwrap();
    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let output = command(&app)
        .with_args(["list", "--parseable"])
        .assert()
        .success();
    let listed = String::from_utf8_lossy(&output.get_output().stdout).into_owned();
    let runtime = dunce::canonicalize(app.join("node_modules/.pnpm-tools/node")).unwrap();
    let is_listed = listed
        .lines()
        .map(dunce::canonicalize)
        .any(|listed_dir| listed_dir.is_ok_and(|listed_dir| listed_dir == runtime));
    let runtime = runtime.display();
    assert!(is_listed, "{runtime} is not listed in:\n{listed}");
}

/// Plug'n'Play without symlinks names the runtime's slot itself, so no link
/// reveals that it is gone.
#[test]
fn a_frozen_repeat_install_restores_a_runtime_plug_n_play_names() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "nodeLinker: pnp\nsymlink: false\n");
    let mut server = mockito::Server::new();
    let fixtures = [runtime_fixture(&mut server, "node", "22.0.0", host_platform(), host_arch())];
    write_runtime_manifest(&workspace, &fixtures);
    write_runtime_lockfile(&workspace, &fixtures);
    let install = || {
        command(&workspace)
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .success();
    };
    install();
    let runtime_slots = root
        .path()
        .join("store")
        .canonicalize()
        .unwrap();
    let manifests: Vec<PathBuf> = walk_runtime_manifests(&runtime_slots);
    assert_eq!(manifests.len(), 1, "{manifests:?}");
    let slot = manifests[0]
        .ancestors()
        .nth(3)
        .unwrap()
        .to_path_buf();
    fs::remove_dir_all(&slot).unwrap();

    install();

    assert!(manifests[0].is_file(), "the repeat install left the runtime missing");
}

/// The `package.json` of every Node.js runtime slot under `dir`.
fn walk_runtime_manifests(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else { return found };
    for entry in entries.map(Result::unwrap) {
        let path = entry.path();
        if path.ends_with("node_modules/node") && path.join("package.json").is_file() {
            found.push(path.join("package.json"));
        } else if entry.file_type().unwrap().is_dir() && !path.ends_with("files") {
            found.extend(walk_runtime_manifests(&path));
        }
    }
    found
}

#[test]
fn list_reports_the_runtime_of_a_root_with_an_external_modules_dir() {
    let root = tempfile::tempdir().unwrap();
    let modules_dir = root.path().join("external/node_modules");
    let workspace = prepare_workspace(&root, &format!("modulesDir: {}\n", modules_dir.display()));
    let mut server = mockito::Server::new();
    let fixtures = [runtime_fixture(&mut server, "node", "22.0.0", host_platform(), host_arch())];
    write_runtime_manifest(&workspace, &fixtures);
    write_runtime_lockfile(&workspace, &fixtures);
    command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let output = command(&workspace)
        .with_args(["list", "--parseable"])
        .assert()
        .success();
    let listed = String::from_utf8_lossy(&output.get_output().stdout).into_owned();
    let runtime = dunce::canonicalize(modules_dir.join(".pnpm-tools/node")).unwrap();
    let is_listed = listed
        .lines()
        .map(dunce::canonicalize)
        .any(|listed_dir| listed_dir.is_ok_and(|listed_dir| listed_dir == runtime));
    let runtime = runtime.display();
    assert!(is_listed, "{runtime} is not listed in:\n{listed}");
}

/// `--os` selects the runtime archive, and so the slot the repeat install
/// has to find.
#[test]
fn a_frozen_repeat_install_restores_the_runtime_of_the_selected_platform() {
    let root = tempfile::tempdir().unwrap();
    let workspace = prepare_workspace(&root, "nodeLinker: pnp\nsymlink: false\n");
    let mut server = mockito::Server::new();
    let mut linux = runtime_fixture(&mut server, "node", "22.0.0", "linux", "x64");
    let windows = runtime_fixture(&mut server, "node", "22.0.0", "win32", "x64");
    linux.resolution["variants"]
        .as_array_mut()
        .unwrap()
        .push(windows.resolution["variants"][0].clone());
    let fixtures = [linux];
    write_runtime_manifest(&workspace, &fixtures);
    write_runtime_lockfile(&workspace, &fixtures);
    let install = |os: &str| {
        command(&workspace)
            .with_args([
                "install",
                "--frozen-lockfile",
                "--os",
                os,
                "--cpu",
                "x64",
                "--libc",
                "glibc",
            ])
            .assert()
            .success();
    };
    install("linux");
    let store = root
        .path()
        .join("store")
        .canonicalize()
        .unwrap();
    let linux_manifests = walk_runtime_manifests(&store);
    install("win32");
    let windows_manifest = walk_runtime_manifests(&store)
        .into_iter()
        .find(|manifest| !linux_manifests.contains(manifest))
        .expect("the win32 runtime slot");
    fs::remove_dir_all(
        windows_manifest
            .ancestors()
            .nth(3)
            .unwrap(),
    )
    .unwrap();

    install("win32");

    assert!(windows_manifest.is_file(), "the repeat install left the win32 runtime missing");
}
