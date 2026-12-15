//! `publish --recursive --new-version`: every selected package is set to the
//! given version before publishing, mirroring
//! `pnpm version <version> -r --no-git-tag-version` followed by
//! `pnpm publish -r`.

use super::{
    clear_ci,
    private_pkg,
    public_pkg,
    write_registry_npmrc,
    write_workspace,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use mockito::Matcher;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use serde_json::Value;
use std::fs;

#[test]
fn recursive_new_version_bumps_and_publishes_every_selected_package() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("project-1")), ("project-2", public_pkg("project-2"))],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    // The already-published probe runs after the bump, so it asks about the
    // new version; a 404 answers "not published" for either.
    let probe_1 = server
        .mock("GET", "/project-1")
        .with_status(404)
        .create();
    let probe_2 = server
        .mock("GET", "/project-2")
        .with_status(404)
        .create();
    let put_1 = server
        .mock("PUT", "/project-1")
        .match_body(Matcher::PartialJsonString(r#"{"dist-tags":{"latest":"3.0.0"}}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();
    let put_2 = server
        .mock("PUT", "/project-2")
        .match_body(Matcher::PartialJsonString(r#"{"dist-tags":{"latest":"3.0.0"}}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--new-version")
        .with_arg("3.0.0")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    probe_1.assert();
    probe_2.assert();
    put_1.assert();
    put_2.assert();
    for name in ["project-1", "project-2"] {
        let manifest: Value = serde_json::from_str(
            &fs::read_to_string(workspace.join(name).join("package.json")).expect("read"),
        )
        .expect("parse package.json");
        assert_eq!(manifest["version"], "3.0.0", "{name} must stay bumped on disk");
    }

    drop(root);
}

/// A private package gets the new version on disk, as `pnpm version -r`
/// would bump it, but is not published.
#[test]
fn recursive_new_version_bumps_but_skips_private_packages() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[("project-1", public_pkg("project-1")), ("project-2", private_pkg("project-2"))],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    let probe = server
        .mock("GET", "/project-1")
        .with_status(404)
        .create();
    let put_1 = server
        .mock("PUT", "/project-1")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();
    let put_2 = server
        .mock("PUT", "/project-2")
        .expect(0)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--new-version")
        .with_arg("3.0.0")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    probe.assert();
    put_1.assert();
    put_2.assert();
    for name in ["project-1", "project-2"] {
        let manifest: Value = serde_json::from_str(
            &fs::read_to_string(workspace.join(name).join("package.json")).expect("read"),
        )
        .expect("parse package.json");
        assert_eq!(manifest["version"], "3.0.0", "{name} must stay bumped on disk");
    }

    drop(root);
}

/// A dependency installed before the bump sits in `node_modules` with the old
/// version. The packed manifest must still reference the bumped workspace
/// version, not the stale installed copy.
#[test]
fn recursive_new_version_packs_workspace_deps_at_the_bumped_version() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[
            ("project-1", public_pkg("project-1")),
            (
                "project-2",
                serde_json::json!({
                    "name": "project-2",
                    "version": "1.0.0",
                    "dependencies": { "project-1": "workspace:*" },
                }),
            ),
        ],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));
    let installed = workspace.join("project-2/node_modules/project-1");
    fs::create_dir_all(&installed).expect("create the installed copy");
    fs::write(installed.join("package.json"), r#"{"name":"project-1","version":"1.0.0"}"#)
        .expect("write the stale installed manifest");

    server
        .mock("GET", "/project-1")
        .with_status(404)
        .create();
    server
        .mock("GET", "/project-2")
        .with_status(404)
        .create();
    let put_1 = server
        .mock("PUT", "/project-1")
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();
    let put_2 = server
        .mock("PUT", "/project-2")
        .match_body(Matcher::PartialJsonString(
            r#"{"versions":{"3.0.0":{"dependencies":{"project-1":"3.0.0"}}}}"#.to_owned(),
        ))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--new-version")
        .with_arg("3.0.0")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    put_1.assert();
    put_2.assert();

    drop(root);
}

/// The `--filter` selection is made before the bump. Selected again
/// afterwards, `...dep` would lose the consumer: its `workspace:^1.0.0` no
/// longer matches `dep@2.0.0`, so it would be bumped but not published.
#[test]
fn recursive_new_version_keeps_the_pre_bump_filter_selection() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[
            ("dep", public_pkg("dep")),
            (
                "consumer",
                serde_json::json!({
                    "name": "consumer",
                    "version": "1.0.0",
                    "dependencies": { "dep": "workspace:^1.0.0" },
                }),
            ),
        ],
    );
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    let probes = ["dep", "consumer"].map(|name| {
        server
            .mock("GET", format!("/{name}").as_str())
            .with_status(404)
            .create()
    });
    let puts = ["dep", "consumer"].map(|name| {
        server
            .mock("PUT", format!("/{name}").as_str())
            .match_body(
                Matcher::PartialJsonString(r#"{"dist-tags":{"latest":"2.0.0"}}"#.to_owned()),
            )
            .with_status(200)
            .with_body("{}")
            .expect(1)
            .create()
    });

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("--filter")
        .with_arg("...dep")
        .with_arg("publish")
        .with_arg("--new-version")
        .with_arg("2.0.0")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    for mock in probes.iter().chain(&puts) {
        mock.assert();
    }

    drop(root);
}

#[test]
fn recursive_new_version_rejects_a_publish_directory_outside_the_workspace() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let outside = root.path().join("outside");
    fs::create_dir(&outside).expect("create the outside dir");
    fs::write(outside.join("package.json"), public_pkg("outside").to_string())
        .expect("write the outside manifest");
    write_workspace(
        &workspace,
        &[
            ("project-1", public_pkg("project-1")),
            (
                "project-2",
                serde_json::json!({
                    "name": "project-2",
                    "version": "1.0.0",
                    "publishConfig": { "directory": "../../outside" },
                }),
            ),
        ],
    );

    let assert = clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--new-version")
        .with_arg("3.0.0")
        .with_arg("--no-git-checks")
        .assert()
        .failure();

    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_INVALID_PUBLISH_DIRECTORY"), "stderr: {stderr}");
    for manifest in [
        workspace.join("project-1/package.json"),
        workspace.join("project-2/package.json"),
        outside.join("package.json"),
    ] {
        let manifest: Value =
            serde_json::from_str(&fs::read_to_string(&manifest).expect("read")).expect("parse");
        assert_eq!(manifest["version"], "1.0.0", "{} must stay unchanged", manifest["name"]);
    }

    drop(root);
}

#[test]
fn recursive_new_version_bumps_a_publish_directory_inside_the_workspace() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    write_workspace(
        &workspace,
        &[(
            "project-1",
            serde_json::json!({
                "name": "project-1",
                "version": "1.0.0",
                "publishConfig": { "directory": "../dist/project-1" },
            }),
        )],
    );
    let dist = workspace.join("dist/project-1");
    fs::create_dir_all(&dist).expect("create the publish dir");
    fs::write(dist.join("package.json"), public_pkg("project-1").to_string())
        .expect("write the publish dir manifest");
    write_registry_npmrc(&workspace, &format!("{}/", server.url()));

    server
        .mock("GET", "/project-1")
        .with_status(404)
        .create();
    let put = server
        .mock("PUT", "/project-1")
        .match_body(Matcher::PartialJsonString(r#"{"dist-tags":{"latest":"3.0.0"}}"#.to_owned()))
        .with_status(200)
        .with_body("{}")
        .expect(1)
        .create();

    clear_ci(pacquet, &workspace)
        .with_arg("-r")
        .with_arg("publish")
        .with_arg("--new-version")
        .with_arg("3.0.0")
        .with_arg("--no-git-checks")
        .assert()
        .success();

    put.assert();
    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(dist.join("package.json")).expect("read"))
            .expect("parse");
    assert_eq!(manifest["version"], "3.0.0");

    drop(root);
}
