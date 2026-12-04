//! End-to-end coverage for the `dedupeInjectedDeps` setting.
//!
//! A workspace dep marked `dependenciesMeta[<alias>].injected: true`
//! whose target project has no transitive deps must collapse from
//! `file:<workspace>` back to `link:<rel>` once the dedupe pass
//! recognizes the children-subset case.

use crate::_utils;

use _utils::{
    enable_gvs_in_workspace_yaml,
    pacquet_in,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fs::is_symlink_or_junction,
};
use std::{
    fs,
    process::Command,
};

/// Two-project workspace where `a` injects leaf `b`. With the default
/// `dedupeInjectedDeps: true`, the install pass rewrites `a`'s direct
/// dep from `file:packages/b` back to `link:../b` because `b`'s
/// transitive deps are empty (vacuous subset).
#[test]
fn injected_leaf_workspace_dep_is_deduped_to_link() {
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
        serde_json::json!({ "name": "ws-root", "version": "0.0.0", "private": true }).to_string(),
    )
    .expect("write root package.json");

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str("packages:\n  - 'packages/*'\n");
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    fs::create_dir_all(workspace.join("packages/a")).expect("mkdir packages/a");
    fs::write(
        workspace.join("packages/a/package.json"),
        serde_json::json!({
            "name": "a",
            "version": "1.0.0",
            "dependencies": { "b": "workspace:*" },
            "dependenciesMeta": { "b": { "injected": true } },
        })
        .to_string(),
    )
    .expect("write packages/a/package.json");

    fs::create_dir_all(workspace.join("packages/b")).expect("mkdir packages/b");
    fs::write(
        workspace.join("packages/b/package.json"),
        serde_json::json!({ "name": "b", "version": "1.0.0" }).to_string(),
    )
    .expect("write packages/b/package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let dep = workspace.join("packages/a/node_modules/b");
    assert!(
        is_symlink_or_junction(&dep).expect("query packages/a/node_modules/b"),
        "packages/a/node_modules/b should be a symlink, dedupeInjectedDeps was supposed to rewrite the injected file: dep back to link:",
    );

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let raw = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    let parsed = _utils::read_lockfile(&lockfile_path);
    let a_b = &parsed.importers["packages/a"].dependencies.as_ref().unwrap()[&"b".parse().unwrap()]
        .version;
    assert_eq!(
        a_b.to_string(),
        "link:../b",
        "pnpm-lock.yaml should record b as link:../b under packages/a:\n{raw}",
    );
    assert!(
        !raw.contains("file:packages/b"),
        "pnpm-lock.yaml should not retain the file:packages/b snapshot after dedupe:\n{raw}",
    );

    drop((root, mock_instance));
}

/// `injectWorkspacePackages: true` with a workspace dep (`b`) that has
/// its own dependency (`@pnpm.e2e/foo`), so the injected snapshot has a
/// non-empty child set. The dedupe pass must still collapse `a`'s
/// `file:packages/b` to `link:../b` through the children-subset branch
/// (not just the vacuous empty-children case the leaf test covers), and
/// the `link:` must survive a `remove` that re-resolves the whole
/// workspace. Behavioral analog of pnpm/pnpm#11448, whose single-project
/// `pnpm rm` regression switched such a dep from `link:` to `file:`.
/// Pacquet always re-resolves the full workspace (no single-project
/// mode), so the same resolve path backs both `install` and `remove`.
#[test]
fn injected_workspace_dep_with_children_stays_link_after_remove() {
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
            "dependencies": { "@pnpm.e2e/bar": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write root package.json");

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str("packages:\n  - 'packages/*'\ninjectWorkspacePackages: true\n");
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    fs::create_dir_all(workspace.join("packages/a")).expect("mkdir packages/a");
    fs::write(
        workspace.join("packages/a/package.json"),
        serde_json::json!({
            "name": "a",
            "version": "1.0.0",
            "dependencies": { "b": "workspace:*" },
        })
        .to_string(),
    )
    .expect("write packages/a/package.json");

    fs::create_dir_all(workspace.join("packages/b")).expect("mkdir packages/b");
    fs::write(
        workspace.join("packages/b/package.json"),
        serde_json::json!({
            "name": "b",
            "version": "1.0.0",
            "dependencies": { "@pnpm.e2e/foo": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write packages/b/package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let raw = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    let parsed = _utils::read_lockfile(&lockfile_path);
    assert_eq!(
        parsed.importers["packages/a"].dependencies.as_ref().unwrap()[&"b".parse().unwrap()]
            .version
            .to_string(),
        "link:../b",
        "injectWorkspacePackages should dedupe b (which has its own dependency) to link:../b:\n{raw}",
    );
    assert!(
        !raw.contains("file:packages/b"),
        "an injected workspace dep with children must not stay file:packages/b after dedupe:\n{raw}",
    );
    assert!(
        raw.contains("@pnpm.e2e/foo"),
        "b's own dependency should be resolved, proving the injected snapshot has children:\n{raw}",
    );

    // Removing an unrelated root dependency re-resolves the whole
    // workspace; the injected-with-children dedupe must hold across it.
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_arg("remove")
        .with_arg("@pnpm.e2e/bar")
        .assert()
        .success();

    let raw = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml after remove");
    let parsed = _utils::read_lockfile(&lockfile_path);
    assert_eq!(
        parsed.importers["packages/a"].dependencies.as_ref().unwrap()[&"b".parse().unwrap()]
            .version
            .to_string(),
        "link:../b",
        "b must stay link:../b after remove re-resolves the workspace:\n{raw}",
    );
    assert!(
        !raw.contains("file:packages/b"),
        "remove must not switch the injected workspace dep back to file:packages/b:\n{raw}",
    );

    drop((root, mock_instance));
}

/// `injectWorkspacePackages: true` where workspace dep `b` declares a
/// peer dependency (`@pnpm.e2e/foo`) that `a` provides. `b`'s injected
/// resolution then depends on `a`'s peer context, so its importer entry
/// is the peer-suffixed `file:packages/b(@pnpm.e2e/foo@100.0.0)` and
/// must *not* collapse to `link:../b`, a plain link would strip the
/// peer context and change the trust-relevant lockfile identity. The
/// peer-suffixed form must also survive a `remove` that re-resolves the
/// whole workspace. Behavioral analog of the peer-suffixed single-project
/// `pnpm rm` case in pnpm/pnpm#11448; the dedupe pass keeps such an entry
/// in `file:` form because its children (the resolved peer) are not a
/// subset of `b`'s own direct deps.
#[test]
fn injected_peer_suffixed_workspace_dep_stays_file_after_remove() {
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
            "dependencies": { "@pnpm.e2e/bar": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write root package.json");

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str(
        "packages:\n  - 'packages/*'\ninjectWorkspacePackages: true\nautoInstallPeers: false\n",
    );
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    fs::create_dir_all(workspace.join("packages/a")).expect("mkdir packages/a");
    fs::write(
        workspace.join("packages/a/package.json"),
        serde_json::json!({
            "name": "a",
            "version": "1.0.0",
            "dependencies": { "b": "workspace:*", "@pnpm.e2e/foo": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write packages/a/package.json");

    fs::create_dir_all(workspace.join("packages/b")).expect("mkdir packages/b");
    fs::write(
        workspace.join("packages/b/package.json"),
        serde_json::json!({
            "name": "b",
            "version": "1.0.0",
            "peerDependencies": { "@pnpm.e2e/foo": ">=100.0.0" },
        })
        .to_string(),
    )
    .expect("write packages/b/package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let raw = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    let parsed = _utils::read_lockfile(&lockfile_path);
    assert_eq!(
        parsed.importers["packages/a"].dependencies.as_ref().unwrap()[&"b".parse().unwrap()]
            .version
            .to_string(),
        "file:packages/b(@pnpm.e2e/foo@100.0.0)",
        "a peer-resolved injected dep must stay in its peer-suffixed file: form, not collapse to a plain link::\n{raw}",
    );
    assert!(
        !raw.contains("link:../b"),
        "the peer-suffixed injected dep must not be deduped to link:../b, that would strip b's peer context:\n{raw}",
    );

    // Removing an unrelated root dependency re-resolves the whole
    // workspace; the peer-suffixed file: entry must survive intact.
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_arg("remove")
        .with_arg("@pnpm.e2e/bar")
        .assert()
        .success();

    let raw = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml after remove");
    let parsed = _utils::read_lockfile(&lockfile_path);
    assert_eq!(
        parsed.importers["packages/a"].dependencies.as_ref().unwrap()[&"b".parse().unwrap()]
            .version
            .to_string(),
        "file:packages/b(@pnpm.e2e/foo@100.0.0)",
        "the peer-suffixed file: entry must be preserved after remove:\n{raw}",
    );
    assert!(
        !raw.contains("link:../b"),
        "remove must not collapse the peer-suffixed injected dep to link:../b:\n{raw}",
    );

    drop((root, mock_instance));
}

/// With the dedupe pass off, nothing turns an injected workspace dep back
/// into a `link:`, so a recorded `link:` gives way to the injected copy.
/// Regression test for pnpm/pnpm#13754.
#[test]
fn newly_injected_workspace_dep_with_dedupe_off_replaces_recorded_link() {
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
        serde_json::json!({ "name": "ws-root", "version": "0.0.0", "private": true }).to_string(),
    )
    .expect("write root package.json");

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str("packages:\n  - 'packages/*'\ndedupeInjectedDeps: false\n");
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    let a_manifest_path = workspace.join("packages/a/package.json");
    fs::create_dir_all(workspace.join("packages/a")).expect("mkdir packages/a");
    fs::write(
        &a_manifest_path,
        serde_json::json!({
            "name": "a",
            "version": "1.0.0",
            "dependencies": { "b": "workspace:*" },
        })
        .to_string(),
    )
    .expect("write packages/a/package.json");

    fs::create_dir_all(workspace.join("packages/b")).expect("mkdir packages/b");
    fs::write(
        workspace.join("packages/b/package.json"),
        serde_json::json!({ "name": "b", "version": "1.0.0" }).to_string(),
    )
    .expect("write packages/b/package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let raw = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    let parsed = _utils::read_lockfile(&lockfile_path);
    assert_eq!(
        parsed.importers["packages/a"].dependencies.as_ref().unwrap()[&"b".parse().unwrap()]
            .version
            .to_string(),
        "link:../b",
        "the plain install should record b as link:../b under packages/a:\n{raw}",
    );

    fs::write(
        &a_manifest_path,
        serde_json::json!({
            "name": "a",
            "version": "1.0.0",
            "dependencies": { "b": "workspace:*" },
            "dependenciesMeta": { "b": { "injected": true } },
        })
        .to_string(),
    )
    .expect("rewrite packages/a/package.json");

    pacquet_in(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let lockfile = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    assert!(
        lockfile.contains("file:packages/b"),
        "the injected install should record b as file:packages/b under packages/a:\n{lockfile}",
    );
    assert!(
        !lockfile.contains("link:../b"),
        "the injected install must not keep the stale link:../b entry:\n{lockfile}",
    );

    let dep = workspace.join("packages/a/node_modules/b");
    assert!(
        dep.join("package.json").is_file(),
        "packages/a/node_modules/b should resolve to a materialised virtual-store slot",
    );
    assert_ne!(
        fs::canonicalize(&dep).expect("canonicalize packages/a/node_modules/b"),
        fs::canonicalize(workspace.join("packages/b")).expect("canonicalize packages/b"),
        "packages/a/node_modules/b should be an injected copy, not the source project",
    );

    drop((root, mock_instance));
}

/// Same fixture as the dedupe-true test but with
/// `dedupeInjectedDeps: false` in `pnpm-workspace.yaml`: the injected
/// snapshot stays as `file:packages/b` in the importer entry, the
/// lockfile writer's [`ImporterDepVersion::File`] arm formats it, and
/// `create_virtual_store` materialises the source project's contents
/// into the (escaped) `b@file+packages+b` virtual-store slot so the
/// per-importer symlink at `packages/a/node_modules/b` resolves to a
/// real directory. Guards both the lockfile-writer regression on
/// `file:` importer-level depPaths and the materialise step
/// (pnpm/pnpm#12038).
///
/// [`ImporterDepVersion::File`]: pnpm_lockfile::ImporterDepVersion::File
#[test]
fn injected_workspace_dep_with_dedupe_off_writes_file_arm() {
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
        serde_json::json!({ "name": "ws-root", "version": "0.0.0", "private": true }).to_string(),
    )
    .expect("write root package.json");

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str("packages:\n  - 'packages/*'\ndedupeInjectedDeps: false\n");
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    fs::create_dir_all(workspace.join("packages/a")).expect("mkdir packages/a");
    fs::write(
        workspace.join("packages/a/package.json"),
        serde_json::json!({
            "name": "a",
            "version": "1.0.0",
            "dependencies": { "b": "workspace:*" },
            "dependenciesMeta": { "b": { "injected": true } },
        })
        .to_string(),
    )
    .expect("write packages/a/package.json");

    fs::create_dir_all(workspace.join("packages/b")).expect("mkdir packages/b");
    fs::write(
        workspace.join("packages/b/package.json"),
        serde_json::json!({ "name": "b", "version": "1.0.0" }).to_string(),
    )
    .expect("write packages/b/package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    assert!(
        lockfile.contains("file:packages/b"),
        "pnpm-lock.yaml should retain the file:packages/b entry when dedupe is disabled:\n{lockfile}",
    );
    assert!(
        !lockfile.contains("link:../b"),
        "pnpm-lock.yaml should not rewrite the injected dep to link:../b when dedupe is disabled:\n{lockfile}",
    );

    let dep = workspace.join("packages/a/node_modules/b");
    assert!(
        is_symlink_or_junction(&dep).expect("query packages/a/node_modules/b"),
        "packages/a/node_modules/b should be a symlink into the virtual store when dedupe is disabled",
    );
    assert!(
        dep.join("package.json").is_file(),
        "packages/a/node_modules/b should resolve to a materialised slot, create_virtual_store must copy packages/b's contents into the file: snapshot's virtual-store directory (pnpm/pnpm#12038)",
    );

    drop((root, mock_instance));
}

/// Same `dedupeInjectedDeps: false` fixture, but with the global
/// virtual store enabled. The GVS slot path is
/// `<store>/links/<scope>/<name>/<version>/<hash>`, and the `<version>`
/// segment for a `file:` directory dep has no semver to fill it: pnpm's
/// `nameVerFromPkgSnapshot` yields `undefined`, which its
/// `formatGlobalVirtualStorePath` renders as the literal `undefined`
/// segment. Pacquet must do the same, emitting the raw `file:packages/b`
/// version would put a `:` (and an embedded `/`) into the slot path,
/// which Windows rejects with `ERROR_INVALID_NAME`. Regression test for
/// pnpm/pnpm#12038.
#[test]
fn injected_workspace_dep_with_dedupe_off_materialises_under_gvs() {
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
        serde_json::json!({ "name": "ws-root", "version": "0.0.0", "private": true }).to_string(),
    )
    .expect("write root package.json");

    enable_gvs_in_workspace_yaml(
        &workspace,
        "packages:\n  - 'packages/*'\ndedupeInjectedDeps: false\n",
    );

    fs::create_dir_all(workspace.join("packages/a")).expect("mkdir packages/a");
    fs::write(
        workspace.join("packages/a/package.json"),
        serde_json::json!({
            "name": "a",
            "version": "1.0.0",
            "dependencies": { "b": "workspace:*" },
            "dependenciesMeta": { "b": { "injected": true } },
        })
        .to_string(),
    )
    .expect("write packages/a/package.json");

    fs::create_dir_all(workspace.join("packages/b")).expect("mkdir packages/b");
    fs::write(
        workspace.join("packages/b/package.json"),
        serde_json::json!({ "name": "b", "version": "1.0.0" }).to_string(),
    )
    .expect("write packages/b/package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let dep = workspace.join("packages/a/node_modules/b");
    assert!(
        is_symlink_or_junction(&dep).expect("query packages/a/node_modules/b"),
        "packages/a/node_modules/b should be a symlink into the global virtual store",
    );
    assert!(
        dep.join("package.json").is_file(),
        "packages/a/node_modules/b should resolve to a materialised GVS slot (pnpm/pnpm#12038)",
    );

    // The slot path must not embed the raw `file:` version, that is
    // the `ERROR_INVALID_NAME` shape on Windows.
    #[cfg(unix)]
    {
        let target = fs::read_link(&dep).expect("read packages/a/node_modules/b symlink");
        assert!(
            !target.to_string_lossy().contains("file:"),
            "GVS slot path must not contain a `file:` segment with a colon; got {target:?}",
        );
    }

    drop((root, mock_instance));
}

/// `app` injects `mid`, whose peer `leaf` depends on
/// `@pnpm.e2e/has-optional-peer`. `app` also provides that package's
/// optional peer `@pnpm.e2e/peer-c`, so the injected `mid` resolves
/// `leaf` with the peer while `mid`'s own `leaf` does not. `mid` does not
/// install `peer-c`, so its `leaf` variant does not merge into `app`'s, and
/// `app` keeps the injected copy of `mid`. See pnpm/pnpm#16354.
#[test]
fn injected_workspace_dep_stays_a_copy_when_only_its_consumer_supplies_an_optional_peer() {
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
        serde_json::json!({ "name": "ws-root", "version": "0.0.0", "private": true }).to_string(),
    )
    .expect("write root package.json");

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str("packages:\n  - 'packages/*'\ninjectWorkspacePackages: true\n");
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    let projects = [
        (
            "app",
            serde_json::json!({
                "name": "app",
                "version": "1.0.0",
                "dependencies": {
                    "mid": "workspace:*",
                    "leaf": "workspace:*",
                    "@pnpm.e2e/peer-c": "1.0.0",
                },
            }),
        ),
        (
            "mid",
            serde_json::json!({
                "name": "mid",
                "version": "1.0.0",
                "devDependencies": { "leaf": "workspace:^" },
                "peerDependencies": { "leaf": "^1" },
            }),
        ),
        (
            "leaf",
            serde_json::json!({
                "name": "leaf",
                "version": "1.0.0",
                "dependencies": { "@pnpm.e2e/has-optional-peer": "1.0.0" },
            }),
        ),
    ];
    for (dir, manifest) in projects {
        let project_dir = workspace.join("packages").join(dir);
        fs::create_dir_all(&project_dir).expect("create the project dir");
        fs::write(project_dir.join("package.json"), manifest.to_string())
            .expect("write the project manifest");
    }

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    let parsed = _utils::read_lockfile(&lockfile_path);
    assert_eq!(
        parsed.importers["packages/app"].dependencies.as_ref().unwrap()[&"mid".parse().unwrap()]
            .version
            .to_string(),
        "file:packages/mid(leaf@file:packages/leaf(@pnpm.e2e/peer-c@1.0.0))",
        "app should record the injected copy of mid:\n{lockfile}",
    );

    drop((root, mock_instance));
}

/// `q` peer-depends on `@pnpm.e2e/foo`, and `n` depends on `q`. While only
/// the root provides `foo`, `q` binds the same version under the consumer
/// as in `n`'s own context, so `consumer -> n` dedupes to `link:`. Once the
/// consumer provides another version, the injected copy binds that one, so
/// the next install records the copy, as a fresh install does.
/// Covers <https://github.com/pnpm/pnpm/issues/17057>.
#[test]
fn injected_workspace_dep_turns_into_a_copy_when_its_peer_diverges() {
    let fixture = _utils::WorkspaceFixture::new();
    fixture.append_workspace_yaml("injectWorkspacePackages: true\n");
    let write = |dir: &str, manifest: serde_json::Value| {
        let path = fixture.workspace.join("packages").join(dir);
        fs::create_dir_all(&path).expect("create project dir");
        fs::write(path.join("package.json"), manifest.to_string()).expect("write package.json");
    };
    fs::write(
        fixture.workspace.join("package.json"),
        serde_json::json!({ "name": "root", "dependencies": { "@pnpm.e2e/foo": "100.0.0" } })
            .to_string(),
    )
    .expect("write root package.json");
    write("q", serde_json::json!({ "name": "q", "peerDependencies": { "@pnpm.e2e/foo": "*" } }));
    write("n", serde_json::json!({ "name": "n", "dependencies": { "q": "workspace:^" } }));
    write(
        "consumer",
        serde_json::json!({ "name": "consumer", "dependencies": { "n": "workspace:*" } }),
    );
    let n_version = || _utils::importer_version(&fixture.wanted(), "packages/consumer", "n");

    fixture.run(["install"]);
    assert_eq!(n_version(), "link:../n");

    write(
        "consumer",
        serde_json::json!({
            "name": "consumer",
            "dependencies": { "n": "workspace:*", "@pnpm.e2e/foo": "100.1.0" },
        }),
    );
    fixture.run(["install"]);
    let incremental = n_version();
    fs::remove_file(fixture.workspace.join("pnpm-lock.yaml")).expect("remove the lockfile");
    fixture.run(["install"]);

    assert_eq!(incremental, "file:packages/n(@pnpm.e2e/foo@100.1.0)");
    assert_eq!(n_version(), incremental, "a fresh install records the same copy");
}
