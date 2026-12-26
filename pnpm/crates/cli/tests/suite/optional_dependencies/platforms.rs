use super::{
    ManifestDeps,
    WorkspaceFixture,
    append_workspace_yaml_key,
    pnpm_in,
    read_current_lockfile,
    read_skipped,
    read_wanted_lockfile,
    sorted_keys,
    write_manifest,
};
use crate::_utils::{
    assert_success,
    ndjson_records,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;
use std::{
    fs,
    path::Path,
};

#[test]
fn supported_architectures_resolve_prunes_an_optional_subtree_from_the_lockfile() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_manifest(
        &workspace,
        &serde_json::json!({"optionalDependencies": {"@pnpm.e2e/not-compatible-with-any-os": "*"}}),
    );
    append_workspace_yaml_key(
        &workspace,
        "supportedArchitectures",
        "{ resolve: [linux-x64, darwin-arm64], fetch: [linux-x64] }",
    );
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile = read_wanted_lockfile(&workspace);
    assert!(lockfile.packages.as_ref().is_none_or(std::collections::HashMap::is_empty));
    assert_eq!(
        lockfile.settings.unwrap().resolve_platforms.unwrap(),
        ["darwin-arm64", "linux-x64"],
    );
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    drop((root, npmrc_info));
}

#[test]
fn current_fetch_requires_host_coverage_only_when_fetching() {
    let os = pnpm_graph_hasher::host_platform();
    let foreign = if os == "win32" { "darwin-arm64" } else { "win32-x64" };
    for fetch in ["", ", fetch: [current]"] {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        write_manifest(workspace, &serde_json::json!({"name": "sample"}));
        append_workspace_yaml_key(
            workspace,
            "supportedArchitectures",
            format!("{{ resolve: [{foreign}]{fetch} }}"),
        );
        pnpm_in(workspace)
            .with_args(["install", "--lockfile-only"])
            .assert()
            .success();
        for args in [vec!["install"], vec!["install", "--frozen-lockfile"], vec!["fetch"]] {
            let result = pnpm_in(workspace)
                .with_args(args)
                .assert()
                .failure();
            let stderr = String::from_utf8_lossy(&result.get_output().stderr);
            assert!(stderr.contains(&format!("current ({os}-")), "{stderr}");
            assert!(stderr.contains("supportedArchitectures.resolve"), "{stderr}");
        }
    }
}

#[test]
fn skip_optional_dependency_that_does_not_support_the_current_node_version() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "optionalDependencies": { "@pnpm.e2e/for-legacy-node": "*" },
        }),
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();

    assert!(
        !workspace.join("node_modules/@pnpm.e2e/for-legacy-node").exists(),
        "an optional dependency for a legacy Node version must not be linked",
    );
    assert_eq!(read_skipped(&workspace), ["@pnpm.e2e/for-legacy-node@1.0.0"]);

    drop((root, npmrc_info)); // cleanup
}

/// `forceIgnoresPlatform` defaults to `false`, so `--force` skips
/// optional dependencies that do not support the current OS.
#[test]
fn skip_unsupported_os_optional_dependency_when_forcing() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "optionalDependencies": { "@pnpm.e2e/not-compatible-with-any-os": "*" },
        }),
    );

    pacquet
        .with_args(["install", "--force"])
        .assert()
        .success();

    assert!(
        !workspace.join("node_modules/@pnpm.e2e/not-compatible-with-any-os").exists(),
        "--force must not install the platform-incompatible optional dependency",
    );
    assert_eq!(
        read_skipped(&workspace),
        ["@pnpm.e2e/dep-of-optional-pkg@1.0.0", "@pnpm.e2e/not-compatible-with-any-os@1.0.0"],
    );

    drop((root, npmrc_info)); // cleanup
}

/// Under the setting
/// that restores that behaviour.
#[test]
fn force_ignores_platform_installs_unsupported_os_optional_dependency() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "optionalDependencies": { "@pnpm.e2e/not-compatible-with-any-os": "*" },
        }),
    );
    append_workspace_yaml_key(&workspace, "forceIgnoresPlatform", "true");

    pacquet
        .with_args(["install", "--force"])
        .assert()
        .success();

    assert!(
        workspace.join("node_modules/@pnpm.e2e/not-compatible-with-any-os/package.json").exists(),
        "--force under forceIgnoresPlatform must install the platform-incompatible optional dependency",
    );
    assert_eq!(read_skipped(&workspace), Vec::<String>::new());

    drop((root, npmrc_info)); // cleanup
}

/// `install --force --frozen-lockfile` skips the platform-incompatible
/// optional and retains `.modules.yaml.skipped`.
#[test]
pub(super) fn forced_frozen_install_skips_incompatible_optionals() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();

    pacquet
        .with_args(["add", "@pnpm.e2e/pkg-with-optional", "@pnpm.e2e/dep-of-optional-pkg"])
        .assert()
        .success();
    assert_eq!(read_skipped(&workspace), ["@pnpm.e2e/not-compatible-with-any-os@1.0.0"]);

    pnpm_in(&workspace)
        .with_args(["install", "--force", "--frozen-lockfile"])
        .assert()
        .success();

    assert!(
        !workspace.join("node_modules/.pnpm/@pnpm.e2e+not-compatible-with-any-os@1.0.0").exists(),
        "the forced headless install must skip the incompatible optional",
    );
    assert_eq!(read_skipped(&workspace), ["@pnpm.e2e/not-compatible-with-any-os@1.0.0"]);

    drop((root, npmrc_info)); // cleanup
}

/// The subset resolve-path install
/// records the skipped optional subtree in the workspace root's
/// `.modules.yaml`.
#[test]
fn skip_unsupported_optional_when_installing_a_workspace_subset() {
    let fixture = WorkspaceFixture::new();
    fixture.project(
        "project1",
        "project1",
        ManifestDeps {
            optional: &[("@pnpm.e2e/not-compatible-with-any-os", "*")],
            ..Default::default()
        },
    );
    fixture.project(
        "project2",
        "project2",
        ManifestDeps { prod: &[("@pnpm.e2e/pkg-with-1-dep", "100.0.0")], ..Default::default() },
    );
    fixture.run(["install", "--lockfile-only"]);

    fixture.run(["--filter", "project1", "install", "--no-prefer-frozen-lockfile"]);

    assert_eq!(
        read_skipped(&fixture.workspace),
        ["@pnpm.e2e/dep-of-optional-pkg@1.0.0", "@pnpm.e2e/not-compatible-with-any-os@1.0.0"],
    );
}

/// The full flow: skip on install, keep the
/// entries in both lockfiles, record the skip in `.modules.yaml`, restore a
/// previously-skipped package when it becomes a regular dependency, and
/// keep the skip set across a frozen reinstall.
#[test]
fn skip_optional_dependency_that_does_not_support_the_current_os() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    write_manifest(
        &workspace,
        &serde_json::json!({
            "optionalDependencies": { "@pnpm.e2e/not-compatible-with-any-os": "*" },
        }),
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();

    assert!(
        !workspace.join("node_modules/@pnpm.e2e/not-compatible-with-any-os").exists(),
        "the platform-incompatible optional dependency must not be linked",
    );
    assert!(
        !workspace.join("node_modules/.pnpm/@pnpm.e2e+dep-of-optional-pkg@1.0.0").exists(),
        "the dependency of the skipped optional must not be materialized",
    );

    let lockfile = read_wanted_lockfile(&workspace);
    let packages = lockfile.packages.as_ref().expect("lockfile has packages");
    for name in
        ["@pnpm.e2e/not-compatible-with-any-os@1.0.0", "@pnpm.e2e/dep-of-optional-pkg@1.0.0"]
    {
        assert!(
            packages
                .keys()
                .any(|key| key.to_string() == name),
            "the wanted lockfile must keep {name}",
        );
    }
    let current = read_current_lockfile(&workspace);
    let current_packages = current.packages.as_ref().expect("current lockfile has packages");
    assert_eq!(
        sorted_keys(current_packages),
        sorted_keys(packages),
        "the current lockfile must keep the skipped packages' metadata",
    );

    assert_eq!(
        read_skipped(&workspace),
        ["@pnpm.e2e/dep-of-optional-pkg@1.0.0", "@pnpm.e2e/not-compatible-with-any-os@1.0.0"],
    );

    // A previously skipped package is installed once it also becomes a
    // regular dependency.
    pnpm_in(&workspace)
        .with_args(["add", "@pnpm.e2e/dep-of-optional-pkg"])
        .assert()
        .success();
    assert!(
        workspace.join("node_modules/@pnpm.e2e/dep-of-optional-pkg/package.json").exists(),
        "the package must be installed once it is a regular dependency",
    );
    assert_eq!(read_skipped(&workspace), ["@pnpm.e2e/not-compatible-with-any-os@1.0.0"]);

    // The skip set survives a frozen reinstall from scratch.
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    assert!(!workspace.join("node_modules/@pnpm.e2e/not-compatible-with-any-os").exists());
    assert!(workspace.join("node_modules/@pnpm.e2e/dep-of-optional-pkg/package.json").exists());
    assert_eq!(read_skipped(&workspace), ["@pnpm.e2e/not-compatible-with-any-os@1.0.0"]);

    drop((root, npmrc_info)); // cleanup
}

/// The
/// `--os` / `--cpu` overrides pick which platform-specific optional is
/// installed, across the fresh, non-frozen-rewrite, and frozen paths.
#[test]
fn install_optional_dependency_for_the_supported_architectures() {
    for node_linker in ["isolated", "hoisted"] {
        let CommandTempCwd {
            pacquet,
            root,
            workspace,
            npmrc_info,
            ..
        } = CommandTempCwd::init().add_mocked_registry();
        append_workspace_yaml_key(&workspace, "nodeLinker", node_linker);

        // Upstream verifies with `deepRequireCwd`, Node resolution
        // through the dependent, which the `.pnpm/node_modules` fallback
        // also satisfies. The port asserts the equivalent: the slot is
        // materialized and reachable through that resolution fallback.
        let installed_platform_dep = |name: &str| -> bool {
            if node_linker == "hoisted" {
                workspace
                    .join("node_modules/@pnpm.e2e")
                    .join(name)
                    .join("package.json")
                    .exists()
            } else {
                workspace
                    .join(format!("node_modules/.pnpm/@pnpm.e2e+{name}@1.0.0"))
                    .join("node_modules/@pnpm.e2e")
                    .join(name)
                    .join("package.json")
                    .exists()
                    && workspace
                        .join("node_modules/.pnpm/node_modules/@pnpm.e2e")
                        .join(name)
                        .join("package.json")
                        .exists()
            }
        };

        pacquet
            .with_args([
                "add",
                "@pnpm.e2e/has-many-optional-deps@1.0.0",
                "--os",
                "darwin",
                "--cpu",
                "arm64",
            ])
            .assert()
            .success();
        assert!(installed_platform_dep("darwin-arm64"), "nodeLinker={node_linker}");
        assert!(!installed_platform_dep("darwin-x64"), "nodeLinker={node_linker}");

        pnpm_in(&workspace)
            .with_args(["install", "--no-prefer-frozen-lockfile", "--os", "darwin", "--cpu", "x64"])
            .assert()
            .success();
        assert!(installed_platform_dep("darwin-x64"), "nodeLinker={node_linker}");

        pnpm_in(&workspace)
            .with_args(["install", "--frozen-lockfile", "--os", "linux", "--cpu", "x64"])
            .assert()
            .success();
        assert!(installed_platform_dep("linux-x64"), "nodeLinker={node_linker}");

        drop((root, npmrc_info)); // cleanup
    }
}

/// Under `engineStrict`, an incompatible
/// package inside a skipped optional's subtree must not fail the install.
#[test]
fn do_not_fail_on_unsupported_dependency_of_optional_dependency() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    append_workspace_yaml_key(&workspace, "engineStrict", "true");

    pacquet
        .with_args([
            "add",
            "--save-optional",
            "@pnpm.e2e/not-compatible-with-not-compatible-dep@1.0.0",
        ])
        .assert()
        .success();

    let lockfile = read_wanted_lockfile(&workspace);
    let snapshots = lockfile.snapshots.as_ref().expect("lockfile has snapshots");
    let not_compatible = snapshots
        .iter()
        .find(|(key, _)| key.to_string() == "@pnpm.e2e/not-compatible-with-any-os@1.0.0")
        .expect("the transitive incompatible package stays in the lockfile")
        .1;
    assert!(not_compatible.optional);
    assert!(
        snapshots
            .keys()
            .any(|key| key.to_string() == "@pnpm.e2e/dep-of-optional-pkg@1.0.0"),
        "the whole optional subtree stays resolved in the lockfile",
    );

    drop((root, npmrc_info)); // cleanup
}

/// Under `engineStrict`, an
/// installable optional whose *regular* dependency is incompatible
/// fails the install.
#[test]
fn fail_on_unsupported_dependency_of_optional_dependency() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    append_workspace_yaml_key(&workspace, "engineStrict", "true");

    let assert = pacquet
        .with_args(["add", "--save-optional", "@pnpm.e2e/has-not-compatible-dep@1.0.0"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(
        stderr.contains("ERR_PNPM_UNSUPPORTED_PLATFORM"),
        "the incompatible regular dependency of an installable optional must fail the install; got:\n{stderr}",
    );

    drop((root, npmrc_info)); // cleanup
}

/// The lockfile marks
/// the whole subtree `optional: true` because it hangs off a root
/// `optionalDependencies` entry, so only a per-edge dispatch reaches the
/// `engineStrict` failure on the frozen path too.
#[test]
fn fail_on_unsupported_dependency_of_optional_dependency_during_a_headless_install() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();

    pacquet
        .with_args(["add", "--save-optional", "@pnpm.e2e/has-not-compatible-dep@1.0.0"])
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    append_workspace_yaml_key(&workspace, "engineStrict", "true");

    let assert = pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(
        stderr.contains("ERR_PNPM_UNSUPPORTED_PLATFORM"),
        "the frozen install must dispatch per edge like the resolve path; got:\n{stderr}",
    );

    drop((root, npmrc_info)); // cleanup
}

#[test]
fn remove_optional_dependencies_when_architectures_change_and_a_dependency_is_added() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    append_workspace_yaml_key(&workspace, "modulesCacheMaxAge", "0");

    pacquet
        .with_args([
            "add",
            "@pnpm.e2e/parent-of-has-many-optional-deps@1.0.0",
            "--os",
            "darwin,linux,win32",
            "--cpu",
            "arm64,x64",
        ])
        .assert()
        .success();

    pnpm_in(&workspace)
        .with_args(["add", "is-positive@1.0.0", "--os", "darwin", "--cpu", "x64"])
        .assert()
        .success();

    let virtual_store = workspace.join("node_modules/.pnpm");
    for name in ["parent-of-has-many-optional-deps", "has-many-optional-deps", "darwin-x64"] {
        assert!(
            virtual_store
                .join(format!("@pnpm.e2e+{name}@1.0.0"))
                .exists(),
            "{name} must survive the narrowed architecture set",
        );
    }
    assert!(virtual_store.join("is-positive@1.0.0").exists());
    for name in ["darwin-arm64", "linux-x64", "windows-x64"] {
        assert!(
            !virtual_store
                .join(format!("@pnpm.e2e+{name}@1.0.0"))
                .exists(),
            "{name} must be pruned once the architecture set no longer needs it",
        );
    }

    drop((root, npmrc_info)); // cleanup
}

/// The direct dependencies a run of pnpm reports as removed, and how many
/// packages it counts as removed.
fn reported_removals(workspace: &Path, args: &[&str]) -> (Vec<String>, u64) {
    let output = pnpm_in(workspace)
        .with_args(args)
        .with_arg("--reporter=ndjson")
        .output()
        .expect("run pnpm");
    assert_success(&output);
    let records = ndjson_records(&output);
    let names = records
        .iter()
        .filter_map(|record| record["removed"]["name"].as_str())
        .map(str::to_owned)
        .collect();
    let count = records
        .iter()
        .filter_map(|record| record["removed"].as_u64())
        .sum();
    (names, count)
}

/// The lockfile records an optional dependency this host cannot use, but no
/// install puts it in `node_modules`, so none takes it away either.
#[test]
fn a_skipped_optional_dependency_is_not_reported_as_removed() {
    const KEPT: &str = "@pnpm.e2e/not-compatible-with-any-os";
    const DROPPED: &str = "@pnpm.e2e/not-compatible-with-not-compatible-dep";
    for node_linker in ["isolated", "hoisted"] {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        append_workspace_yaml_key(workspace, "nodeLinker", node_linker);
        write_manifest(
            workspace,
            &serde_json::json!({
                "dependencies": { "@pnpm.e2e/foo": "100.0.0" },
                "optionalDependencies": { KEPT: "*", DROPPED: "*" },
            }),
        );

        for args in [["install"].as_slice(), &["add", "@pnpm.e2e/bar"], &["remove", DROPPED]] {
            assert_eq!(
                reported_removals(workspace, args),
                (vec![], 0),
                "nodeLinker={node_linker}, args={args:?}",
            );
        }
    }
}

#[test]
fn an_optional_dependency_is_reported_as_removed_once_the_host_stops_supporting_it() {
    const PKG: &str = "@pnpm.e2e/not-compatible-with-any-os";
    for node_linker in ["isolated", "hoisted"] {
        let fixture = CommandTempCwd::init().add_mocked_registry();
        let workspace = &fixture.workspace;
        append_workspace_yaml_key(workspace, "nodeLinker", node_linker);
        write_manifest(workspace, &serde_json::json!({ "optionalDependencies": { PKG: "*" } }));
        pnpm_in(workspace)
            .with_args(["install", "--os", "this-os-does-not-exist"])
            .assert()
            .success();
        let installed = workspace.join("node_modules").join(PKG);
        assert!(installed.exists(), "nodeLinker={node_linker}");

        let (removed, _) = reported_removals(workspace, &["install"]);
        assert_eq!(removed, [PKG], "nodeLinker={node_linker}");
        assert!(!installed.exists(), "nodeLinker={node_linker}");

        let (removed, _) = reported_removals(workspace, &["add", "@pnpm.e2e/foo@100.0.0"]);
        assert_eq!(removed, [""; 0], "nodeLinker={node_linker}");
    }
}

/// The CLI-flag variant of the `supportedArchitectures` invalidation:
/// `install --os` / `--cpu` after a broader install must not report
/// "Already up to date" (every up-to-date gate compares the CLI-merged
/// value) and the platform packages the narrowed set no longer needs
/// are re-evaluated and pruned.
#[test]
fn cli_architecture_flags_invalidate_the_up_to_date_fast_path() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    append_workspace_yaml_key(&workspace, "modulesCacheMaxAge", "0");

    pacquet
        .with_args([
            "add",
            "@pnpm.e2e/has-many-optional-deps@1.0.0",
            "--os",
            "darwin,linux,win32",
            "--cpu",
            "arm64,x64",
        ])
        .assert()
        .success();

    pnpm_in(&workspace)
        .with_args(["install", "--os", "darwin", "--cpu", "x64"])
        .assert()
        .success();

    let virtual_store = workspace.join("node_modules/.pnpm");
    assert!(virtual_store.join("@pnpm.e2e+darwin-x64@1.0.0").exists());
    for name in ["darwin-arm64", "linux-x64", "windows-x64"] {
        assert!(
            !virtual_store
                .join(format!("@pnpm.e2e+{name}@1.0.0"))
                .exists(),
            "{name} must be pruned once the flag-narrowed architecture set no longer needs it",
        );
    }

    drop((root, npmrc_info)); // cleanup
}

const HOST_OF_SKIPPED_PEER_DEPENDENT: &str = "@pnpm.e2e/has-optional-dep-with-peer";

/// Installs [`HOST_OF_SKIPPED_PEER_DEPENDENT`], whose optional dependency
/// this platform skips and never fetches into the store, and returns the
/// lockfile. An override rewrites a dependency of the skipped package to a
/// range. Then empties the metadata cache and adds a `link:` dependency, so
/// the next install resolves the project again.
fn lock_skipped_peer_dependent_then_add_a_link(
    workspace: &std::path::Path,
    cache_dir: &std::path::Path,
) -> String {
    append_workspace_yaml_key(workspace, "trustLockfile", true);
    append_workspace_yaml_key(
        workspace,
        "overrides",
        "{ '@pnpm.e2e/dep-of-optional-pkg': ^1.0.0 }",
    );
    let host = HOST_OF_SKIPPED_PEER_DEPENDENT;
    write_manifest(workspace, &serde_json::json!({"dependencies": {host: "1.0.0"}}));
    pnpm_in(workspace)
        .with_arg("install")
        .assert()
        .success();
    let locked = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    fs::remove_dir_all(cache_dir).expect("remove the metadata cache");
    fs::create_dir(workspace.join("local")).expect("create the linked directory");
    write_manifest(&workspace.join("local"), &serde_json::json!({"name": "local"}));
    write_manifest(
        workspace,
        &serde_json::json!({"dependencies": {host: "1.0.0", "local": "link:./local"}}),
    );
    locked
}

/// The skipped optional dependency declares a peer, so its locked subtree is
/// not reused as a whole.
#[test]
fn offline_install_keeps_a_locked_optional_dependency_missing_from_the_store() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    let locked_graph = |lockfile: pnpm_lockfile::Lockfile| {
        (lockfile.packages, lockfile.snapshots.expect("lockfile has snapshots"))
    };
    let locked =
        lock_skipped_peer_dependent_then_add_a_link(workspace, &fixture.npmrc_info.cache_dir);
    let locked = locked_graph(serde_saphyr::from_str(&locked).expect("parse pnpm-lock.yaml"));
    let skipped = "@pnpm.e2e/not-compatible-with-any-os-and-has-peer@1.0.0(@pnpm.e2e/peer-c@1.0.0)";
    assert!(locked.1.contains_key(&skipped.parse().expect("parse the snapshot key")));

    pnpm_in(workspace)
        .with_args(["install", "--offline"])
        .assert()
        .success();

    assert_eq!(locked_graph(read_wanted_lockfile(workspace)), locked);
    assert_eq!(read_skipped(workspace), ["@pnpm.e2e/dep-of-optional-pkg@1.0.0", skipped]);
}

/// Without `autoInstallPeers`, the peer provider the snapshot records could
/// as well be a dependency of the package's own, which only its manifest
/// tells apart.
#[test]
fn offline_install_needs_the_manifest_of_a_skipped_peer_dependent_without_auto_install_peers() {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    append_workspace_yaml_key(workspace, "autoInstallPeers", false);
    let locked =
        lock_skipped_peer_dependent_then_add_a_link(workspace, &fixture.npmrc_info.cache_dir);

    let output = pnpm_in(workspace)
        .with_args(["install", "--offline"])
        .assert()
        .failure();

    let stderr = String::from_utf8_lossy(&output.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_NO_OFFLINE_META"), "{stderr}");
    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert_eq!(lockfile, locked);
}

/// The snapshot of the skipped optional dependency was resolved under the
/// override, so it cannot stand in for the package's manifest once the
/// override is gone.
#[test]
fn offline_install_needs_the_manifest_of_a_skipped_optional_dependency_after_an_override_is_removed()
 {
    let fixture = CommandTempCwd::init().add_mocked_registry();
    let workspace = &fixture.workspace;
    append_workspace_yaml_key(workspace, "trustLockfile", true);
    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let without_override = fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml");
    append_workspace_yaml_key(
        workspace,
        "overrides",
        "{ '@pnpm.e2e/not-compatible-with-any-os>@pnpm.e2e/dep-of-optional-pkg': '-' }",
    );
    write_manifest(
        workspace,
        &serde_json::json!({"dependencies": {"@pnpm.e2e/pkg-with-optional": "1.0.0"}}),
    );
    pnpm_in(workspace)
        .with_arg("install")
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let locked = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    assert_eq!(
        sorted_keys(&read_wanted_lockfile(workspace).packages.expect("lockfile has packages")),
        ["@pnpm.e2e/not-compatible-with-any-os@1.0.0", "@pnpm.e2e/pkg-with-optional@1.0.0"],
    );
    fs::remove_dir_all(&fixture.npmrc_info.cache_dir).expect("remove the metadata cache");
    fs::write(&workspace_yaml, without_override).expect("remove the override");

    let output = pnpm_in(workspace)
        .with_args(["install", "--offline"])
        .assert()
        .failure();

    let stderr = String::from_utf8_lossy(&output.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_NO_OFFLINE_META"), "{stderr}");
    assert_eq!(fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml"), locked);
}
