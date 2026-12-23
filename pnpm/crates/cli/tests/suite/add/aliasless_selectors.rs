use super::{
    prod_spec,
    write_json,
};
use crate::_utils::{
    append_workspace_yaml_key,
    pnpm_in,
    read_lockfile,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_lockfile::PkgName;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fixtures::tarball_with_manifest,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::Path,
};

/// Write `<workspace>/localpkg/package.json`, the package the
/// directory-shaped selectors below point at.
fn write_local_package(workspace: &Path) {
    let package_dir = workspace.join("localpkg");
    fs::create_dir_all(&package_dir).expect("create local package dir");
    write_json(
        &package_dir.join("package.json"),
        &serde_json::json!({ "name": "localpkg", "version": "1.0.0" }),
    );
}

/// A bare relative path is a directory dependency, so it saves as
/// `link:`, the protocol the local resolver normalizes an
/// un-injected directory to.
#[test]
fn a_relative_directory_path_saves_as_a_link() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_local_package(&workspace);

    pacquet
        .with_args(["add", "./localpkg"])
        .assert()
        .success();

    assert_eq!(prod_spec(&workspace, "localpkg"), "link:localpkg");
    assert!(
        workspace.join("node_modules/localpkg/package.json").exists(),
        "the local package must be installed",
    );

    drop((root, npmrc_info));
}

/// The `file:` protocol asks for copy semantics, so it is kept.
#[test]
fn the_file_protocol_on_a_directory_is_kept() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_local_package(&workspace);

    pacquet
        .with_args(["add", "file:./localpkg"])
        .assert()
        .success();

    assert_eq!(prod_spec(&workspace, "localpkg"), "file:localpkg");

    drop((root, npmrc_info));
}

/// A `link:` dependency is a symlink, so its peers never resolve from the
/// project that adds it. `pnpm add <dir>` warns the way `pnpm link` does.
#[test]
fn adding_a_directory_with_peer_dependencies_as_a_link_warns() {
    let warnings = add_local_package_with_a_peer("./localpkg");

    assert_eq!(warnings.len(), 1, "expected exactly one warning, got: {warnings:?}");
    assert!(
        warnings[0].contains("has the following peerDependencies specified in its package.json:\n\n  - is-positive@1.0.0"),
        "the warning must list the peer dependencies: {}",
        warnings[0],
    );
    assert!(
        warnings[0].contains(r#"To resolve this, you may use the "file:" protocol to reference the local dependency."#),
        "the warning must suggest the file: protocol: {}",
        warnings[0],
    );
}

/// A `file:` directory is injected, so its peers resolve from the project
/// and there is nothing to warn about.
#[test]
fn adding_a_directory_with_peer_dependencies_through_file_does_not_warn() {
    let warnings = add_local_package_with_a_peer("file:./localpkg");

    assert_eq!(warnings, Vec::<String>::new());
}

/// Add `selector`, pointing at a `localpkg` that declares a peer, and return
/// the messages of the warnings the command reported.
fn add_local_package_with_a_peer(selector: &str) -> Vec<String> {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let package_dir = workspace.join("localpkg");
    fs::create_dir_all(&package_dir).expect("create local package dir");
    write_json(
        &package_dir.join("package.json"),
        &serde_json::json!({
            "name": "localpkg",
            "version": "1.0.0",
            "peerDependencies": { "is-positive": "1.0.0" },
        }),
    );

    let output = pacquet
        .with_args(["--reporter=ndjson", "add", selector])
        .output()
        .expect("spawn pacquet add");
    assert!(output.status.success(), "add should succeed: {output:?}");

    let stderr = String::from_utf8(output.stderr).expect("stderr is utf-8");
    let warnings = stderr
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .filter_map(Result::ok)
        .filter(|event| event["name"] == "pnpm")
        .filter(|event| event["level"] == "warn")
        .filter_map(|event| event["message"].as_str().map(str::to_string))
        .collect();

    drop((root, npmrc_info));
    warnings
}

/// A local tarball's name lives in the `package.json` it bundles, so
/// the archive has to be read before the manifest entry can be
/// written.
#[test]
fn a_local_tarball_path_saves_as_a_file_spec() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("pkg-from-tarball-1.0.0.tgz"),
        tarball_with_manifest(
            &serde_json::json!({ "name": "pkg-from-tarball", "version": "1.0.0" }),
        ),
    )
    .expect("write tarball");

    pacquet
        .with_args(["add", "./pkg-from-tarball-1.0.0.tgz"])
        .assert()
        .success();

    assert_eq!(prod_spec(&workspace, "pkg-from-tarball"), "file:pkg-from-tarball-1.0.0.tgz");
    assert!(
        workspace.join("node_modules/pkg-from-tarball/package.json").exists(),
        "the tarball package must be installed",
    );

    drop((root, npmrc_info));
}

/// A remote tarball is the same shape one step further out: the name
/// is inside the archive, so the resolver downloads it.
///
/// The URL points at the mocked registry through `localhost` while it
/// is configured as `127.0.0.1`, so the prefix doesn't match and the
/// tarball resolver (not the npm resolver) claims it (see
/// `tarball_url_dependency.rs`).
#[test]
fn a_remote_tarball_url_is_saved_verbatim() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let tarball = format!(
        "{}is-positive/-/is-positive-1.0.0.tgz",
        mock_instance.url().replace("127.0.0.1", "localhost"),
    );

    pacquet
        .with_args(["add", &tarball])
        .assert()
        .success();

    assert_eq!(prod_spec(&workspace, "is-positive"), tarball);
    assert!(
        workspace.join("node_modules/is-positive/package.json").exists(),
        "the remote tarball package must be installed",
    );

    drop((root, mock_instance));
}

#[test]
fn adding_a_new_unnamed_tarball_url_replaces_the_existing_dependency() {
    assert_unnamed_tarball_replacement("3.1.0");
}

#[test]
fn adding_a_new_unnamed_tarball_url_replaces_the_existing_dependency_at_the_same_version() {
    assert_unnamed_tarball_replacement("1.0.0");
}

fn assert_unnamed_tarball_replacement(new_version: &str) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let registry = mock_instance.url().replace("127.0.0.1", "localhost");
    let old_tarball = format!("{registry}is-positive/-/is-positive-1.0.0.tgz");
    let new_tarball = format!("{registry}is-positive/-/is-positive-{new_version}.tgz?revision=2");
    let installed_version = || {
        let manifest: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(workspace.join("node_modules/is-positive/package.json"))
                .expect("read installed package.json"),
        )
        .expect("parse installed package.json");
        manifest["version"]
            .as_str()
            .unwrap()
            .to_string()
    };

    pnpm_in(&workspace)
        .with_args(["add", &old_tarball])
        .assert()
        .success();
    assert_eq!(installed_version(), "1.0.0");
    let old_package_dir = fs::canonicalize(workspace.join("node_modules/is-positive"))
        .expect("resolve installed package directory");
    pnpm_in(&workspace)
        .with_args(["add", &new_tarball])
        .assert()
        .success();

    assert_eq!(prod_spec(&workspace, "is-positive"), new_tarball);
    assert_eq!(installed_version(), new_version);
    let new_package_dir = fs::canonicalize(workspace.join("node_modules/is-positive"))
        .expect("resolve updated package directory");
    dbg!(&old_package_dir, &new_package_dir);
    assert_ne!(new_package_dir, old_package_dir);
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = read_lockfile(&lockfile_path);
    dbg!(&lockfile);
    let dependency = &lockfile.importers["."].dependencies.as_ref().unwrap()
        [&"is-positive".parse::<PkgName>().unwrap()];
    assert_eq!(dependency.specifier, new_tarball);
    assert_eq!(dependency.version.to_string(), new_tarball);
    let package_keys: Vec<_> = lockfile.packages
        .as_ref()
        .unwrap()
        .keys()
        .map(ToString::to_string)
        .collect();
    assert_eq!(dbg!(package_keys), [format!("is-positive@{new_tarball}")]);

    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_eq!(installed_version(), new_version);
    assert_eq!(dbg!(read_lockfile(&lockfile_path)), lockfile);

    drop((root, mock_instance));
}

/// A catalog measures a relative path from `pnpm-workspace.yaml`'s own
/// directory, not from the project that declares the dependency, so
/// `catalogMode` has to leave a local specifier direct, cataloging it
/// would point it somewhere else than where `pnpm add` was run.
#[test]
fn a_local_directory_is_not_auto_cataloged() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_local_package(&workspace);
    append_workspace_yaml_key(&workspace, "catalogMode", "prefer");

    pacquet
        .with_args(["add", "./localpkg"])
        .assert()
        .success();

    assert_eq!(prod_spec(&workspace, "localpkg"), "link:localpkg");
    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
        .expect("read pnpm-workspace.yaml");
    assert!(
        !workspace_yaml.contains("localpkg"),
        "the local dependency must not reach the catalog:\n{workspace_yaml}",
    );

    drop((root, npmrc_info));
}

/// The name keys the manifest entry and names the `node_modules`
/// directory the package is linked into, so a directory that declares
/// none is refused instead of guessed at, and the project is left
/// untouched.
#[test]
fn a_directory_declaring_no_name_is_refused() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let package_dir = workspace.join("nameless");
    fs::create_dir_all(&package_dir).expect("create local package dir");
    write_json(&package_dir.join("package.json"), &serde_json::json!({ "version": "1.0.0" }));
    write_json(
        &workspace.join("package.json"),
        &serde_json::json!({ "name": "project", "version": "1.0.0" }),
    );
    let manifest_before =
        fs::read_to_string(workspace.join("package.json")).expect("read manifest");

    let output = pacquet
        .with_args(["add", "./nameless"])
        .output()
        .expect("run pnpm add");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDERR:\n{stderr}\n");
    assert!(!output.status.success());
    assert!(stderr.contains("ERR_PNPM_MISSING_PACKAGE_NAME"), "stderr:\n{stderr}");
    assert_eq!(
        fs::read_to_string(workspace.join("package.json")).expect("reread manifest"),
        manifest_before,
    );

    drop((root, npmrc_info));
}

/// A path after `<name>@` saves under the same `link:` protocol as the
/// path alone. The bare form can fail the lockfile check of the next
/// install when the directory is missing (pnpm/pnpm#18700).
#[test]
fn a_named_relative_directory_path_saves_as_a_link() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_local_package(&workspace);

    pacquet
        .with_args(["add", "localpkg@./localpkg", "missing@missing dir/x"])
        .assert()
        .success();

    assert_eq!(prod_spec(&workspace, "localpkg"), "link:localpkg");
    assert_eq!(prod_spec(&workspace, "missing"), "link:missing dir/x");
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    drop((root, npmrc_info));
}
