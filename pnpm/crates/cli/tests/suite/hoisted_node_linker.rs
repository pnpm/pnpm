//! End-to-end coverage for `nodeLinker: hoisted` on the
//! **fresh-lockfile** install path (no checked-in lockfile, not
//! `--frozen-lockfile`). Covers pnpm/pnpm#11871.

pub use _utils::*;

use crate::_utils;

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_fs::symlink_dir;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fs::{
        bump_mtime,
        is_symlink_or_junction,
    },
};
use std::{
    fs,
    path::Path,
    process::Command,
};

/// Replace the `pnpm-workspace.yaml` written by `add_mocked_registry`
/// with one that keeps the mock's `storeDir` / `cacheDir` and appends
/// `extra` (e.g. `nodeLinker: hoisted`).
fn write_workspace_yaml(workspace: &Path, extra: &str) {
    let yaml = format!("storeDir: ../pacquet-store\ncacheDir: ../pacquet-cache\n{extra}");
    fs::write(workspace.join("pnpm-workspace.yaml"), yaml).expect("write pnpm-workspace.yaml");
}

/// Write a `package.json` with the given `dependencies` object.
#[expect(
    clippy::needless_pass_by_value,
    reason = "test helper called many times with json!(...) literals; owned arg keeps call sites clean"
)]
fn write_manifest(workspace: &Path, deps: serde_json::Value) {
    let manifest = serde_json::json!({ "dependencies": deps });
    fs::write(workspace.join("package.json"), manifest.to_string()).expect("write package.json");
}

/// `true` when `relative` resolves to a real directory (not a symlink
/// or junction) under `workspace`. This is the hoisted-linker
/// contract: regular deps are materialized as real directories, not
/// symlinks into a virtual store.
fn is_real_dir(workspace: &Path, relative: &str) -> bool {
    let path = workspace.join(relative);
    path.is_dir() && !is_symlink_or_junction(&path).unwrap()
}

/// Build a fresh `pacquet` `Command` rooted at `workspace`. Needed to
/// drive a second invocation in the same workspace because
/// [`assert_cmd::Command::assert`] consumes the wrapped command. The
/// mock registry is configured through the workspace's `.npmrc` /
/// `pnpm-workspace.yaml`, so a command that merely runs in `workspace`
/// inherits it without extra env.
fn pnpm_at(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(workspace)
}

/// `rm -rf` that tolerates an already-absent path.
fn fs_remove_dir_all(path: &Path) {
    match fs::remove_dir_all(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => panic!("remove {path:?}: {error}"),
    }
}

/// Change the integrity `node_modules/.pnpm/lock.yaml` records for
/// `dep_path`, leaving the wanted lockfile alone. The previous install's
/// resolution then differs from the wanted one while the dep path and
/// the manifest version on disk stay the same.
fn retouch_recorded_integrity(workspace: &Path, dep_path: &str) {
    let path = workspace.join("node_modules/.pnpm/lock.yaml");
    let recorded = fs::read_to_string(&path).expect("read the current lockfile");
    let key = format!("\n  {dep_path}:\n");
    let key_at = recorded
        .find(&key)
        .unwrap_or_else(|| panic!("{dep_path} is in the current lockfile:\n{recorded}"));
    const MARKER: &str = "integrity: sha512-";
    let value_at = key_at
        + recorded[key_at..]
            .find(MARKER)
            .unwrap_or_else(|| {
                panic!("{dep_path} records an integrity in the current lockfile:\n{recorded}")
            })
        + MARKER.len();
    let mut retouched = recorded.clone();
    let replacement = if &recorded[value_at..=value_at] == "A" { "B" } else { "A" };
    retouched.replace_range(value_at..=value_at, replacement);
    fs::write(&path, retouched).expect("write the current lockfile");
}

/// Read the `version` field of the `package.json` at
/// `workspace/relative`. Used by the workspace tests to tell which
/// version of a conflicting dependency landed at each location.
fn read_pkg_version(workspace: &Path, relative: &str) -> String {
    let manifest = fs::read_to_string(workspace.join(relative).join("package.json"))
        .unwrap_or_else(|error| panic!("read {relative}/package.json: {error}"));
    let parsed: serde_json::Value =
        serde_json::from_str(&manifest).expect("parse package.json as JSON");
    parsed["version"]
        .as_str()
        .expect("package.json has a string version")
        .to_string()
}

/// Direct deps land as real directories at the project root and a
/// version-conflicting transitive nests under its consumer. `send`
/// pulls `ms@2.x` while the root pins `ms@1.0.0`, so the root keeps
/// `1.0.0` and `send` nests its own `ms`. `.modules.yaml` records the
/// hoisted linker.
///
/// The upstream test also removes `node_modules/send` and reinstalls
/// to assert it is re-added; that re-add is the partial-install path
/// and is omitted here.
#[test]
fn installing_with_hoisted_node_linker() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(
        &workspace,
        serde_json::json!({ "send": "0.17.2", "has-flag": "1.0.0", "ms": "1.0.0" }),
    );
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    assert!(is_real_dir(&workspace, "node_modules/send"), "send should be a real directory");
    assert!(
        is_real_dir(&workspace, "node_modules/has-flag"),
        "has-flag should be a real directory",
    );
    assert!(is_real_dir(&workspace, "node_modules/ms"), "ms should be a real directory");
    // Version conflict: send needs ms@2.x, the root pins ms@1.0.0, so
    // send keeps its own copy nested.
    assert!(
        workspace.join("node_modules/send/node_modules/ms").exists(),
        "send's conflicting ms should nest under send/node_modules/ms",
    );

    // `.modules.yaml` is written JSON-with-quoted-keys (valid YAML);
    // a substring match avoids dragging in a YAML parser, matching the
    // convention in the sibling `hoist.rs` tests.
    let modules_yaml = fs::read_to_string(workspace.join("node_modules/.modules.yaml"))
        .expect("read .modules.yaml");
    assert!(
        modules_yaml.contains(r#""nodeLinker": "hoisted""#),
        ".modules.yaml should record the hoisted linker; got:\n{modules_yaml}",
    );

    drop((root, mock_instance));
}

/// The `added` counter on the progress line is fed by
/// `pnpm:progress imported`, which under `nodeLinker: hoisted` only
/// the hoisted linker emits, an install that materializes packages
/// must move it off zero (pnpm/pnpm#14348).
#[test]
fn the_progress_line_counts_the_packages_the_hoisted_linker_added() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace, serde_json::json!({ "@pnpm.e2e/pkg-with-1-dep": "100.0.0" }));
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");

    let output = pnpm_at(&workspace)
        .with_args(["install"])
        .output()
        .expect("run pnpm install");
    assert!(output.status.success(), "install failed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(
        stdout.contains("Progress: resolved 2, reused 0, downloaded 2, added 2, done"),
        "stdout:\n{stdout}",
    );

    drop((root, mock_instance));
}

/// With `lockfile: false` the hoisted install still materializes a
/// real directory and writes no `pnpm-lock.yaml`.
#[test]
fn installing_with_hoisted_node_linker_and_no_lockfile() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace, serde_json::json!({ "ms": "1.0.0" }));
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\nlockfile: false\n");

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    assert!(is_real_dir(&workspace, "node_modules/ms"), "ms should be a real directory");
    assert!(
        !workspace.join("pnpm-lock.yaml").exists(),
        "no lockfile should be written when lockfile: false",
    );

    drop((root, mock_instance));
}

/// The headless (frozen-lockfile) path materializes the hoisted
/// layout from a pre-existing lockfile, reproducing the same
/// real-dir + version-conflict-nesting shape as a fresh install.
#[test]
fn installing_with_hoisted_node_linker_frozen() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(
        &workspace,
        serde_json::json!({ "send": "0.17.2", "has-flag": "1.0.0", "ms": "1.0.0" }),
    );
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");

    // Seed the lockfile and node_modules.
    pacquet
        .with_args(["install"])
        .assert()
        .success();
    assert!(workspace.join("pnpm-lock.yaml").exists(), "first install writes the lockfile");

    // Tear down node_modules so the frozen install is a pure replay.
    fs_remove_dir_all(&workspace.join("node_modules"));

    pnpm_at(&workspace)
        .with_arg("install")
        .with_arg("--frozen-lockfile")
        .assert()
        .success();

    assert!(is_real_dir(&workspace, "node_modules/send"), "send is a real dir after frozen replay");
    assert!(is_real_dir(&workspace, "node_modules/ms"), "ms is a real dir after frozen replay");
    assert!(
        workspace.join("node_modules/send/node_modules/ms").exists(),
        "send's conflicting ms nests under send after frozen replay",
    );

    let modules_yaml = fs::read_to_string(workspace.join("node_modules/.modules.yaml"))
        .expect("read .modules.yaml");
    assert!(
        modules_yaml.contains(r#""nodeLinker": "hoisted""#),
        ".modules.yaml records the hoisted linker; got:\n{modules_yaml}",
    );

    drop((root, mock_instance));
}

/// Workspace-wide hoisting under the frozen path. When the root
/// importer and a workspace project pin conflicting versions of one
/// name, the root's version wins the top-level slot (root deps rank
/// first in the hoister's preference order) and the project's
/// version nests under its own `node_modules`.
#[test]
fn installing_in_a_workspace_with_hoisted_node_linker_frozen() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "ws-root",
            "version": "0.0.0",
            "private": true,
            "dependencies": { "ms": "2.1.3" },
        })
        .to_string(),
    )
    .expect("write root package.json");

    write_workspace_yaml(&workspace, "nodeLinker: hoisted\npackages:\n  - 'packages/*'\n");

    fs::create_dir_all(workspace.join("packages/foo")).expect("mkdir packages/foo");
    fs::write(
        workspace.join("packages/foo/package.json"),
        serde_json::json!({
            "name": "foo",
            "version": "1.0.0",
            "dependencies": { "ms": "2.0.0" },
        })
        .to_string(),
    )
    .expect("write packages/foo/package.json");

    // Seed the lockfile, then replay frozen.
    pacquet
        .with_args(["install"])
        .assert()
        .success();
    fs_remove_dir_all(&workspace.join("node_modules"));
    fs_remove_dir_all(&workspace.join("packages/foo/node_modules"));

    pnpm_at(&workspace)
        .with_arg("install")
        .with_arg("--frozen-lockfile")
        .assert()
        .success();

    assert!(is_real_dir(&workspace, "node_modules/ms"), "root ms is a real dir");
    assert_eq!(
        read_pkg_version(&workspace, "node_modules/ms"),
        "2.1.3",
        "the root importer's ms@2.1.3 wins the top-level slot",
    );
    assert!(
        is_real_dir(&workspace, "packages/foo/node_modules/ms"),
        "foo's conflicting ms is a real dir nested under foo",
    );
    assert_eq!(
        read_pkg_version(&workspace, "packages/foo/node_modules/ms"),
        "2.0.0",
        "foo's conflicting ms@2.0.0 nests under the project",
    );

    drop((root, mock_instance));
}

/// `hoistingLimits: dependencies` borders each direct dependency, so
/// `send`'s transitive `ms` stays nested under `send` instead of
/// hoisting to the root.
#[test]
fn hoisting_limits_prevents_hoisting() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace, serde_json::json!({ "send": "0.17.2" }));
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\nhoistingLimits: dependencies\n");

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    assert!(
        !workspace.join("node_modules/ms").exists(),
        "ms should not be hoisted to the root when send's deps are bordered",
    );
    assert!(
        workspace.join("node_modules/send/node_modules/ms").exists(),
        "ms should stay nested under send",
    );

    drop((root, mock_instance));
}

#[test]
fn hoisting_limits_do_not_repeat_a_peer_the_project_provides() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let dependencies = serde_json::json!({ "@pnpm.e2e/has-y-peer": "1.0.0", "@pnpm/y": "1.0.0" });
    write_manifest(&workspace, dependencies.clone());
    write_workspace_yaml(
        &workspace,
        "nodeLinker: hoisted\nhoistingLimits: projects\npackages:\n  - example\n",
    );
    let example = workspace.join("example");
    fs::create_dir_all(&example).expect("mkdir example");
    write_manifest(&example, dependencies);

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    for project in [&workspace, &example] {
        assert_eq!(read_pkg_version(project, "node_modules/@pnpm/y"), "1.0.0");
        let host = project.join("node_modules/@pnpm.e2e/has-y-peer");
        assert!(host.join("package.json").exists(), "{} is installed", host.display());
        assert!(
            !host.join("node_modules/@pnpm/y").exists(),
            "{} has no copy of the peer next to it",
            host.display(),
        );
    }

    drop((root, mock_instance));
}

/// `externalDependencies: [ms]` reserves the root `ms` slot for an
/// external linker, so `ms` is not hoisted to the root and stays
/// nested under `send`.
#[test]
fn external_dependencies_prevents_hoisting_to_root() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace, serde_json::json!({ "send": "0.17.2" }));
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\nexternalDependencies:\n  - ms\n");

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    assert!(
        !workspace.join("node_modules/ms").exists(),
        "ms should not be hoisted to the root when declared external",
    );
    assert!(
        workspace.join("node_modules/send/node_modules/ms").exists(),
        "ms should stay nested under send",
    );

    drop((root, mock_instance));
}

/// With `autoInstallPeers: true`, `react-dom`'s `react` peer is
/// resolved and lands as a real directory at the hoisted root.
#[test]
fn peer_dependencies_installed_with_auto_install_peers() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace, serde_json::json!({ "react-dom": "18.2.0" }));
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\nautoInstallPeers: true\n");

    pacquet
        .with_args(["install"])
        .assert()
        .success();

    assert!(
        workspace.join("node_modules/react").exists(),
        "react peer should be installed under the hoisted root",
    );

    drop((root, mock_instance));
}

/// A cached occurrence of an npm-aliased package in a peer cycle must
/// reuse the fully walked occurrence's final depPath. Otherwise the
/// lockfile points at a peer-suffixed snapshot that was never emitted,
/// and the following frozen install cannot replay it.
#[test]
fn frozen_install_replays_a_cached_cyclic_alias_peer_snapshot() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "cached-cyclic-alias-peer",
            "version": "1.0.0",
            "devDependencies": {
                "devtools": "npm:@pnpm.e2e/peer-a@1.0.0",
                "vite": "npm:@pnpm.e2e/foo@1.0.0",
                "vite-plus": "npm:@pnpm.e2e/pkg-with-1-dep@100.0.0"
            }
        })
        .to_string(),
    )
    .expect("write package.json");
    write_workspace_yaml(
        &workspace,
        concat!(
            "nodeLinker: hoisted\n",
            "packageExtensions:\n",
            "  '@pnpm.e2e/foo@1.0.0':\n",
            "    peerDependencies:\n",
            "      devtools: '*'\n",
            "    peerDependenciesMeta:\n",
            "      devtools:\n",
            "        optional: true\n",
            "  '@pnpm.e2e/peer-a@1.0.0':\n",
            "    peerDependencies:\n",
            "      vite: '*'\n",
            "  '@pnpm.e2e/pkg-with-1-dep@100.0.0':\n",
            "    dependencies:\n",
            "      '@pnpm.e2e/foo': 1.0.0\n",
        ),
    );

    pacquet
        .with_args(["install", "--lockfile-only", "--ignore-scripts"])
        .assert()
        .success();
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile", "--ignore-scripts"])
        .assert()
        .success();

    drop((root, mock_instance));
}

fn run_node_with_package_map(workspace: &Path, script: &Path) -> std::process::Output {
    Command::new("node")
        .with_arg(format!(
            "--experimental-package-map={}",
            workspace.join("node_modules/.package-map.json").display(),
        ))
        .with_arg(script)
        .with_current_dir(workspace)
        .output()
        .expect("run Node.js")
}

fn package_map_contents(workspace: &Path) -> String {
    fs::read_to_string(workspace.join("node_modules/.package-map.json"))
        .unwrap_or_else(|error| format!("failed to read package map: {error}"))
}

fn root_dependency_dir(workspace: &Path, name: &str) -> std::path::PathBuf {
    let package_map: serde_json::Value =
        serde_json::from_str(&package_map_contents(workspace)).expect("parse package map");
    let dependency_id =
        package_map["packages"]["."]["dependencies"][name].as_str().expect("root dependency id");
    let url = package_map["packages"][dependency_id]["url"].as_str().expect("dependency url");
    workspace.join("node_modules").join(url)
}

fn node_major() -> u32 {
    let output = Command::new("node")
        .with_arg("--version")
        .output()
        .expect("run node --version");
    assert!(output.status.success(), "node --version should succeed");
    let version = String::from_utf8(output.stdout).expect("node version is utf8");
    version
        .trim()
        .strip_prefix('v')
        .unwrap_or_else(|| version.trim())
        .split('.')
        .next()
        .expect("node version has a major")
        .parse()
        .expect("node major is numeric")
}

/// The subset
/// install lands the selected project's dependency at the workspace
/// root, the unselected dependency is absent, and the wanted lockfile keeps
/// the unselected importer's entries.
#[test]
fn install_only_dependencies_of_specified_importer_with_hoisted_linker() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("nodeLinker: hoisted\n");
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[("@pnpm.e2e/foo", "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[("@foo/no-deps", "1.0.0")], ..Default::default() },
    );

    fixture.run(["--filter", "project-1", "install"]);

    assert!(
        is_real_dir(&fixture.workspace, "node_modules/@pnpm.e2e/foo"),
        "the selected project's dependency must be hoisted to the workspace root",
    );
    assert!(
        !fixture.workspace.join("node_modules/@foo/no-deps").exists(),
        "unselected project's dependency must not be installed",
    );
    let wanted = fixture.wanted();
    assert_eq!(importer_version(&wanted, "packages/project-2", "@foo/no-deps"), "1.0.0");
}

#[test]
fn install_filter_prod_with_hoisted_linker_and_shamefully_hoist() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("nodeLinker: hoisted\nshamefullyHoist: true\n");
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps {
            prod: &[("is-positive", "1.0.0")],
            dev: &[("@pnpm.e2e/foo", "1.0.0")],
            ..Default::default()
        },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps {
            prod: &[("is-negative", "1.0.0")],
            dev: &[("@foo/no-deps", "1.0.0")],
            ..Default::default()
        },
    );

    fixture.run(["--filter", "project-1...", "--prod", "install"]);

    assert!(
        is_real_dir(&fixture.workspace, "node_modules/is-positive"),
        "the selected project's prod dependency must be hoisted to the workspace root",
    );
    assert!(
        !fixture.workspace.join("node_modules/@pnpm.e2e/foo").exists(),
        "selected project's dev dependency must not be installed under --prod",
    );
    assert!(
        !fixture.workspace.join("node_modules/is-negative").exists(),
        "unselected project's prod dependency must not be installed",
    );
    assert!(
        !fixture.workspace.join("node_modules/@foo/no-deps").exists(),
        "unselected project's dev dependency must not be installed",
    );
}

/// The projects share the root `node_modules`, so a filtered install keeps
/// the packages of the projects an earlier install put there
/// ([pnpm/pnpm#16483](https://github.com/pnpm/pnpm/issues/16483)).
#[test]
fn filtered_install_keeps_the_packages_of_installed_projects_with_hoisted_linker() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("nodeLinker: hoisted\n");
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[("is-positive", "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[("is-negative", "1.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);

    fixture.append_workspace_yaml("dedupePeerDependents: false\n");
    bump_mtime(&fixture.workspace.join("pnpm-workspace.yaml"));
    fixture.run(["--filter", "project-1", "install"]);

    assert!(is_real_dir(&fixture.workspace, "node_modules/is-positive"));
    assert!(
        is_real_dir(&fixture.workspace, "node_modules/is-negative"),
        "the unselected project's dependency must stay installed",
    );
}

/// A filtered install of one project after a filtered install of another
/// installs its own dependencies and keeps the other's. A project neither
/// install selected stays out even when it shares a dependency with one.
#[test]
fn filtered_installs_of_different_projects_add_up_with_hoisted_linker() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("nodeLinker: hoisted\n");
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[("is-positive", "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[("is-negative", "1.0.0")], ..Default::default() },
    );
    fixture.project(
        "project-3",
        "project-3",
        ManifestDeps {
            prod: &[("is-positive", "1.0.0"), ("@foo/no-deps", "1.0.0")],
            ..Default::default()
        },
    );

    fixture.run(["--filter", "project-1", "install"]);
    fixture.run(["--filter", "project-2", "install"]);

    assert!(is_real_dir(&fixture.workspace, "node_modules/is-positive"));
    assert!(is_real_dir(&fixture.workspace, "node_modules/is-negative"));
    assert!(
        !fixture.workspace.join("node_modules/@foo/no-deps").exists(),
        "a project no install selected must stay uninstalled",
    );
}

/// A version that lost the root slot and later wins it must leave no
/// nested copy behind: the stale entry would keep shadowing the root for
/// that project, which is the duplication this layout avoids.
#[test]
fn a_nested_copy_is_removed_once_its_version_wins_the_root_slot() {
    const SCRIPTS: &str = "@pnpm.e2e/pre-and-postinstall-scripts-example";
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml(&format!(
        "nodeLinker: hoisted\nallowBuilds:\n  '{SCRIPTS}': true\n",
    ));
    let loser = fixture.project(
        "loser",
        "loser",
        ManifestDeps { prod: &[(SCRIPTS, "2")], ..Default::default() },
    );
    for dir in ["winner-a", "winner-b"] {
        fixture.project(dir, dir, ManifestDeps { prod: &[(SCRIPTS, "1")], ..Default::default() });
    }
    fixture.run(["install"]);
    assert_eq!(
        read_pkg_version(&loser, &format!("node_modules/{SCRIPTS}")),
        "2.0.0",
        "the minority version starts out nested",
    );

    // Flip the majority so the formerly nested version wins the root slot.
    for dir in ["winner-a", "winner-b"] {
        fixture.project(dir, dir, ManifestDeps { prod: &[(SCRIPTS, "2")], ..Default::default() });
    }
    fixture.run(["install"]);

    assert_eq!(
        read_pkg_version(&fixture.workspace, &format!("node_modules/{SCRIPTS}")),
        "2.0.0",
        "the new majority version must hold the root slot",
    );
    assert!(
        !loser
            .join("node_modules")
            .join(SCRIPTS)
            .exists(),
        "the stale nested copy must not survive the transition",
    );

    // The same must hold for a link left behind by an install that did
    // materialize the root-slot winner inside the project.
    let stale = loser.join("node_modules").join(SCRIPTS);
    fs::create_dir_all(stale.parent().expect("scope dir")).expect("create the scope dir");
    symlink_dir(&fixture.workspace.join("node_modules").join(SCRIPTS), &stale)
        .expect("plant a stale link");
    // The repeat-install short-circuit would report the unchanged
    // workspace up to date without ever reaching the linker.
    fs::remove_file(fixture.workspace.join("node_modules/.pnpm-workspace-state-v1.json"))
        .expect("remove the workspace state");
    fixture.run(["install"]);

    assert!(!stale.exists(), "a stale project-local link must not survive a reinstall");
}

#[test]
fn bins_of_a_nested_copy_are_removed_with_it() {
    const BIN_PKG: &str = "@pnpm.e2e/hello-world-js-bin";
    const BIN_NAME: &str = "hello-world-js-bin";
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("nodeLinker: hoisted\n");
    fixture.project(
        "project-1",
        "project-1",
        ManifestDeps { prod: &[(BIN_PKG, "1.0.0")], ..Default::default() },
    );
    let project_2 = fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(BIN_PKG, "0.0.0")], ..Default::default() },
    );
    let project_bin_entries = || -> Vec<String> {
        fs::read_dir(project_2.join("node_modules/.bin"))
            .expect("read project-2 node_modules/.bin")
            .map(|entry| {
                entry
                    .expect("read .bin entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|name| name.starts_with(BIN_NAME))
            .collect()
    };
    fixture.run(["install"]);
    assert_eq!(read_pkg_version(&project_2, &format!("node_modules/{BIN_PKG}")), "0.0.0");
    assert!(!project_bin_entries().is_empty(), "the nested copy links its command");

    fixture.project(
        "project-2",
        "project-2",
        ManifestDeps { prod: &[(BIN_PKG, "1.0.0")], ..Default::default() },
    );
    fixture.run(["install"]);

    assert!(
        !project_2
            .join("node_modules")
            .join(BIN_PKG)
            .exists(),
        "the nested copy is deduped",
    );
    assert_eq!(
        project_bin_entries(),
        Vec::<String>::new(),
        "no command of the removed copy survives",
    );
    assert_bin_linked(&fixture.workspace.join("node_modules/.bin").join(BIN_NAME));
}

/// On registry-mock fixtures:
/// re-adding at `@latest` replaces the on-disk hoisted directory with
/// the newly resolved version.
#[test]
fn overwriting_is_positive_with_latest() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");

    pacquet
        .with_args(["add", "@pnpm.e2e/dep-of-pkg-with-1-dep@100.0.0"])
        .assert()
        .success();
    assert_eq!(
        read_pkg_version(&workspace, "node_modules/@pnpm.e2e/dep-of-pkg-with-1-dep"),
        "100.0.0",
    );

    pnpm_at(&workspace)
        .with_args(["add", "@pnpm.e2e/dep-of-pkg-with-1-dep@latest"])
        .assert()
        .success();
    let on_disk = read_pkg_version(&workspace, "node_modules/@pnpm.e2e/dep-of-pkg-with-1-dep");
    assert_ne!(on_disk, "100.0.0", "the hoisted directory must be overwritten with `latest`");
    let manifest = fs::read_to_string(workspace.join("package.json")).expect("read package.json");
    let manifest: serde_json::Value = serde_json::from_str(&manifest).expect("parse package.json");
    let spec = manifest["dependencies"]["@pnpm.e2e/dep-of-pkg-with-1-dep"]
        .as_str()
        .expect("dep recorded in the manifest");
    assert!(spec.contains(&on_disk), "manifest spec {spec:?} must pin the on-disk {on_disk}");

    drop((root, mock_instance));
}

/// A pre-existing wrong occupant
/// (a symlink squatting the package's path) is replaced by the real
/// package.
#[test]
fn overwriting_existing_files_in_node_modules() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");

    fs::create_dir_all(workspace.join("node_modules")).expect("create node_modules");
    symlink_dir(&workspace, &workspace.join("node_modules/is-positive"))
        .expect("plant a wrong occupant symlink");

    pacquet
        .with_args(["add", "is-positive@1.0.0"])
        .assert()
        .success();
    assert_eq!(read_pkg_version(&workspace, "node_modules/is-positive"), "1.0.0");
    assert!(
        is_real_dir(&workspace, "node_modules/is-positive"),
        "the squatting symlink must be replaced by the real package directory",
    );

    drop((root, mock_instance));
}

/// Updating the parent replaces its directory but keeps the untouched
/// nested conflict copy.
#[test]
fn preserve_subdeps_on_update() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");

    pacquet
        .with_args(["add", "@pnpm.e2e/foobarqar@1.0.0", "@pnpm.e2e/bar@100.1.0"])
        .assert()
        .success();
    assert_eq!(read_pkg_version(&workspace, "node_modules/@pnpm.e2e/bar"), "100.1.0");
    assert_eq!(
        read_pkg_version(&workspace, "node_modules/@pnpm.e2e/foobarqar/node_modules/@pnpm.e2e/bar"),
        "100.0.0",
    );

    pnpm_at(&workspace)
        .with_args(["add", "@pnpm.e2e/foobarqar@1.0.1"])
        .assert()
        .success();
    assert_eq!(read_pkg_version(&workspace, "node_modules/@pnpm.e2e/bar"), "100.1.0");
    assert_eq!(read_pkg_version(&workspace, "node_modules/@pnpm.e2e/foobarqar"), "1.0.1");
    assert_eq!(
        read_pkg_version(&workspace, "node_modules/@pnpm.e2e/foobarqar/node_modules/@pnpm.e2e/bar"),
        "100.0.0",
        "the nested conflict copy must survive the parent's update",
    );

    drop((root, mock_instance));
}

/// The added dep hoists into the
/// shared root `node_modules` and only the targeted member's manifest
/// changes.
#[test]
fn adding_a_new_dependency_to_a_workspace_project() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(
        &workspace,
        "nodeLinker: hoisted\npackages:\n  - project-1\n  - project-2\n",
    );
    fs::write(workspace.join("package.json"), serde_json::json!({ "name": "root" }).to_string())
        .expect("write root package.json");
    for (name, deps) in [
        ("project-1", serde_json::json!({ "@pnpm.e2e/bar": "100.0.0" })),
        ("project-2", serde_json::json!({ "@pnpm.e2e/foobarqar": "1.0.0" })),
    ] {
        fs::create_dir_all(workspace.join(name)).expect("create member dir");
        fs::write(
            workspace.join(name).join("package.json"),
            serde_json::json!({ "name": name, "version": "1.0.0", "dependencies": deps })
                .to_string(),
        )
        .expect("write member package.json");
    }
    pacquet
        .with_arg("install")
        .assert()
        .success();

    pnpm_at(&workspace.join("project-1"))
        .with_args(["add", "--save-dev", "is-negative@1.0.0"])
        .assert()
        .success();

    let manifest = fs::read_to_string(workspace.join("project-1/package.json"))
        .expect("read project-1 package.json");
    let manifest: serde_json::Value = serde_json::from_str(&manifest).expect("parse manifest");
    assert_eq!(manifest["dependencies"], serde_json::json!({ "@pnpm.e2e/bar": "100.0.0" }));
    assert_eq!(manifest["devDependencies"], serde_json::json!({ "is-negative": "1.0.0" }));
    assert_eq!(read_pkg_version(&workspace, "node_modules/@pnpm.e2e/bar"), "100.0.0");
    assert_eq!(read_pkg_version(&workspace, "node_modules/is-negative"), "1.0.0");

    drop((root, mock_instance));
}

/// The aliased dir, the
/// real-named dir, and the aliasing package all materialize, at one
/// underlying version.
#[test]
fn installing_same_package_with_alias_and_no_alias() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");

    pacquet
        .with_args([
            "add",
            "@pnpm.e2e/pkg-with-1-aliased-dep@100.0.0",
            "@pnpm.e2e/dep-of-pkg-with-1-dep@^100.0.0",
        ])
        .assert()
        .success();

    assert_eq!(
        read_pkg_version(&workspace, "node_modules/@pnpm.e2e/pkg-with-1-aliased-dep"),
        "100.0.0",
    );
    let direct = read_pkg_version(&workspace, "node_modules/@pnpm.e2e/dep-of-pkg-with-1-dep");
    let aliased = read_pkg_version(&workspace, "node_modules/dep");
    assert_eq!(direct, aliased, "alias and real name must resolve to one version");
    assert_eq!(direct, "100.1.0");

    drop((root, mock_instance));
}

/// The self-peer must not be recorded as a
/// `peerDependencies` entry in the lockfile.
#[test]
fn package_that_is_peer_dependency_of_itself() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\n");

    pacquet
        .with_args(["add", "@pnpm.e2e/peer-of-itself@1.0.0"])
        .assert()
        .success();
    assert!(workspace.join("node_modules/@pnpm.e2e/peer-of-itself").exists());

    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    let lockfile: pnpm_lockfile::Lockfile =
        serde_saphyr::from_str(&lockfile).expect("parse pnpm-lock.yaml");
    let packages = lockfile.packages.expect("lockfile has a packages section");
    let (_, metadata) = packages
        .iter()
        .find(|(key, _)| key.to_string() == "@pnpm.e2e/peer-of-itself@1.0.0")
        .expect("peer-of-itself is recorded in packages");
    assert!(
        metadata.peer_dependencies.is_none(),
        "a self-peer must not be recorded as a peerDependencies entry: {:?}",
        metadata.peer_dependencies,
    );

    drop((root, mock_instance));
}

/// A hoist pattern is inert under `nodeLinker: hoisted`. The isolated
/// hoist writes symlinks into `<virtual_store>/node_modules`, and the
/// hoisted linker builds no virtual store to point them at, so the plan
/// is suppressed rather than producing links to nowhere.
///
/// Both paths must agree: the frozen path suppresses the plan by passing
/// `is_hoisted` into `compute_hoist_plan`, while the fresh path only
/// reaches that call inside its isolated branch. This pins the shared
/// outcome so the two cannot drift apart.
#[test]
fn hoist_patterns_are_inert_under_the_hoisted_linker() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(&workspace, serde_json::json!({ "send": "0.17.2" }));
    write_workspace_yaml(
        &workspace,
        "nodeLinker: hoisted\npublicHoistPattern:\n  - '*'\nhoistPattern:\n  - '*'\n",
    );

    let assert_no_isolated_hoist = |stage: &str| {
        assert!(
            is_real_dir(&workspace, "node_modules/send"),
            "{stage}: the hoisted linker still lands real directories",
        );
        assert!(
            !workspace.join("node_modules/.pnpm/node_modules").exists(),
            "{stage}: no private-hoist dir, because there is no virtual store to hoist into",
        );
        let modules_yaml = fs::read_to_string(workspace.join("node_modules/.modules.yaml"))
            .expect("read .modules.yaml");
        assert!(
            modules_yaml.contains(r#""hoistedDependencies": {}"#),
            "{stage}: the isolated hoist recorded nothing; got:\n{modules_yaml}",
        );
    };

    pacquet
        .with_args(["install"])
        .assert()
        .success();
    assert_no_isolated_hoist("fresh");

    fs_remove_dir_all(&workspace.join("node_modules"));
    pnpm_at(&workspace)
        .with_arg("install")
        .with_arg("--frozen-lockfile")
        .assert()
        .success();
    assert_no_isolated_hoist("frozen");

    drop((root, mock_instance));
}

/// Two projects on the same `@pnpm.e2e/abc@1.0.0` but on different
/// `peer-a` versions give the lockfile two peer variants of one package
/// version. pnpm hoists such variants into a single root copy; nesting
/// a second, identical copy under the project only costs disk and
/// install time.
///
/// Collapsing the variants leaves only one of the two snapshot keys in
/// the dep graph, so the package map is asserted too: a project that
/// declared the *other* variant must still resolve the dependency it
/// declared, through the one copy at the root.
#[test]
fn peer_variants_of_one_version_share_the_root_slot() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("nodeLinker: hoisted\nnodeExperimentalPackageMap: true\n");
    let deps_with_peer_a_1_0_0 = [
        ("@pnpm.e2e/abc", "1.0.0"),
        ("@pnpm.e2e/peer-a", "1.0.0"),
        ("@pnpm.e2e/peer-b", "1.0.0"),
        ("@pnpm.e2e/peer-c", "1.0.0"),
    ];
    let deps_with_peer_a_1_0_1 = [
        ("@pnpm.e2e/abc", "1.0.0"),
        ("@pnpm.e2e/peer-a", "1.0.1"),
        ("@pnpm.e2e/peer-b", "1.0.0"),
        ("@pnpm.e2e/peer-c", "1.0.0"),
    ];
    let on_peer_a_1_0_0 = fixture.project(
        "a",
        "a",
        ManifestDeps { prod: &deps_with_peer_a_1_0_0, ..Default::default() },
    );
    let on_peer_a_1_0_1 = fixture.project(
        "b",
        "b",
        ManifestDeps { prod: &deps_with_peer_a_1_0_1, ..Default::default() },
    );

    fixture.run(["install"]);

    assert!(
        is_real_dir(&fixture.workspace, "node_modules/@pnpm.e2e/abc"),
        "the shared version holds the root slot",
    );
    for project in [&on_peer_a_1_0_0, &on_peer_a_1_0_1] {
        assert!(
            !project.join("node_modules/@pnpm.e2e/abc").exists(),
            "a peer variant of the root version must not nest its own copy: {project:?}",
        );
    }

    let package_map: serde_json::Value =
        serde_json::from_str(&package_map_contents(&fixture.workspace))
            .expect("parse the package map");
    for project in ["a", "b"] {
        let dependency_id = package_map["packages"][format!("../packages/{project}")]
            ["dependencies"]["@pnpm.e2e/abc"]
            .as_str()
            .unwrap_or_else(|| panic!("packages/{project} declares @pnpm.e2e/abc"));
        assert_eq!(
            package_map["packages"][dependency_id]["url"], "./@pnpm.e2e/abc",
            "packages/{project} resolves @pnpm.e2e/abc through the root copy",
        );
    }
}

#[test]
fn peer_variants_with_distinct_peers_are_nested_for_node_resolution() {
    let fixture = WorkspaceFixture::new();
    fixture.append_workspace_yaml("nodeLinker: hoisted\nautoInstallPeers: false\n");
    let deps_with_peer_a_1_0_0 =
        [("@pnpm.e2e/abc-optional-peers-meta-only", "1.0.0"), ("@pnpm.e2e/peer-a", "1.0.0")];
    let deps_with_peer_a_1_0_1 =
        [("@pnpm.e2e/abc-optional-peers-meta-only", "1.0.0"), ("@pnpm.e2e/peer-a", "1.0.1")];
    fixture.project("a", "a", ManifestDeps { prod: &deps_with_peer_a_1_0_0, ..Default::default() });
    fixture.project("b", "b", ManifestDeps { prod: &deps_with_peer_a_1_0_1, ..Default::default() });

    fixture.run(["install"]);

    let output = Command::new("node")
        .with_arg("-e")
        .with_arg(
            r"const path = require('node:path'); const fs = require('node:fs'); for (const project of ['a', 'b']) { const projectDir = path.resolve('packages', project); const abcDir = path.dirname(require.resolve('@pnpm.e2e/abc-optional-peers-meta-only/package.json', { paths: [projectDir] })); const peerManifest = require.resolve('@pnpm.e2e/peer-a/package.json', { paths: [abcDir] }); process.stdout.write(`${project}:${JSON.parse(fs.readFileSync(peerManifest, 'utf8')).version}\n`); }",
        )
        .with_current_dir(&fixture.workspace)
        .output()
        .expect("run Node.js module resolution");
    assert!(output.status.success(), "Node.js resolution failed: {output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).expect("Node.js output is UTF-8"),
        "a:1.0.0\nb:1.0.1\n",
    );
}

/// The host and the root share one snapshot of `has-y-peer`, whose
/// `@pnpm/y` peer resolves to the root's 2.0.0. The host depends on
/// `@pnpm/y@1.0.0` itself, which must not give it a second copy of
/// `has-y-peer` (pnpm/pnpm#18003).
#[test]
fn identical_peer_bindings_share_one_copy_under_a_conflicting_host() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_manifest(
        &workspace,
        serde_json::json!({
            "@pnpm.e2e/has-y-peer": "1.0.0",
            "@pnpm.e2e/has-has-y-peer-only-as-peer-and-y": "1.0.0",
            "@pnpm/y": "2.0.0",
        }),
    );
    write_workspace_yaml(&workspace, "nodeLinker: hoisted\nautoInstallPeers: false\n");

    let assert_layout = |install: &str| {
        let host = "node_modules/@pnpm.e2e/has-has-y-peer-only-as-peer-and-y";
        assert!(
            !workspace
                .join(host)
                .join("node_modules/@pnpm.e2e/has-y-peer")
                .exists(),
            "{install}: the host reuses the root copy of has-y-peer",
        );
        assert_eq!(read_pkg_version(&workspace, &format!("{host}/node_modules/@pnpm/y")), "1.0.0");

        let output = Command::new("node")
            .with_arg("-e")
            .with_arg(
                r"const fs = require('node:fs'); const path = require('node:path'); const version = (request, from) => JSON.parse(fs.readFileSync(require.resolve(`${request}/package.json`, { paths: [from] }), 'utf8')).version; const host = path.dirname(require.resolve('@pnpm.e2e/has-has-y-peer-only-as-peer-and-y/package.json')); const client = path.dirname(require.resolve('@pnpm.e2e/has-y-peer/package.json', { paths: [host] })); process.stdout.write(`host:${version('@pnpm/y', host)} client:${version('@pnpm/y', client)} shared:${client === path.dirname(require.resolve('@pnpm.e2e/has-y-peer/package.json'))}\n`);",
            )
            .with_current_dir(&workspace)
            .output()
            .expect("run Node.js module resolution");
        assert!(output.status.success(), "{install}: Node.js resolution failed: {output:?}");
        assert_eq!(
            String::from_utf8(output.stdout).expect("Node.js output is UTF-8"),
            "host:1.0.0 client:2.0.0 shared:true\n",
            "{install}",
        );
    };

    pacquet
        .with_args(["install"])
        .assert()
        .success();
    assert_layout("fresh install");

    fs_remove_dir_all(&workspace.join("node_modules"));
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_layout("frozen install");

    drop((root, mock_instance));
}

#[cfg(unix)]
mod local_symlinks;

mod modules_dir;

mod nested_projects;

mod peer_bindings;

mod repeat_install;

mod scripts;

mod summary;
