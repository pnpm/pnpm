use super::{
    install_with_peer_alias_deps,
    new_pacquet_command,
    read_lockfile,
};
use assert_cmd::assert::OutputAssertExt;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fs::bump_mtime,
};
use std::fs;

/// `@pnpm.e2e/abc-parent-with-missing-peers@1.0.0` depends on
/// `@pnpm.e2e/abc@1.0.0`, which declares `peer-a`, `peer-b`, and
/// `peer-c` as peer dependencies. The parent provides none of them.
/// With `auto-install-peers` enabled (pacquet's default, matching
/// pnpm), all three peers should appear in `node_modules/.pnpm/`.
/// Without the orchestrator's hoist loop they'd be missing, and the
/// peer-resolution issue list would carry three entries.
///
/// Transitive auto-installed peers are NOT also linked at
/// `node_modules/<alias>`, only the manifest's own dependencies become
/// importer-level lockfile entries, so transitive peers live in
/// `snapshots:` / `packages:` only and consumers reach them through
/// their parent's slot's `node_modules`. Hoisting them at the importer
/// would require listing them in `importer.dependencies`, which breaks
/// the lockfile/manifest satisfaction check and pushes every later
/// install onto the fresh-resolve path.
#[test]
fn auto_install_peers_hoists_missing_peers_at_importer() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/abc-parent-with-missing-peers": "1.0.0",
        },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let pnpm_dir = workspace.join("node_modules/.pnpm");
    let entries: Vec<String> = fs::read_dir(&pnpm_dir)
        .map(|dir| {
            dir.filter_map(Result::ok)
                .map(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        })
        .unwrap_or_default();
    for peer in ["peer-a", "peer-b", "peer-c"] {
        // The registry's `^1.0.0` resolves to the latest 1.x; assert on
        // the slot prefix rather than a specific version so a registry
        // bump doesn't churn this test.
        let prefix = format!("@pnpm.e2e+{peer}@1.");
        assert!(
            entries
                .iter()
                .filter(|name| name.starts_with(&prefix))
                .any(|name| !name.contains('_')),
            "expected {peer} to be auto-installed; .pnpm/ entries: {entries:?}",
        );
    }

    drop((root, mock_instance));
}

#[test]
fn auto_installed_peer_bins_are_linked_at_workspace_root() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let member_dir = workspace.join("packages/app");
    fs::create_dir_all(&member_dir).expect("create workspace member");
    fs::write(member_dir.join("package.json"), r#"{"name":"app","version":"1.0.0"}"#)
        .expect("write member manifest");
    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read workspace settings");
    workspace_yaml.push_str("packages:\n  - packages/*\nautoInstallPeers: true\n");
    fs::write(workspace_yaml_path, workspace_yaml).expect("write workspace settings");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root-fixture",
            "private": true,
            "devDependencies": {
                "@pnpm.e2e/pkg-with-peer-having-bin": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write root manifest");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let bin = workspace.join(if cfg!(windows) {
        "node_modules/.bin/peer-with-bin.cmd"
    } else {
        "node_modules/.bin/peer-with-bin"
    });
    assert!(bin.exists(), "auto-installed peer bin should be linked at workspace root");
    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert!(
        !lockfile.importers["."].dependencies
            .as_ref()
            .is_some_and(|deps| {
                deps.keys()
                    .any(|name| name.to_string() == "@pnpm.e2e/peer-with-bin")
            }),
        "auto-installed peers should not become importer dependencies",
    );

    fs::remove_dir_all(workspace.join("node_modules")).expect("remove installed modules");
    new_pacquet_command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(bin.exists(), "frozen reinstall should restore the peer bin");

    fs::remove_file(&bin).expect("remove peer bin");
    fs::write(
        member_dir.join("package.json"),
        serde_json::json!({
            "name": "app",
            "version": "1.0.0",
            "dependencies": { "@pnpm.e2e/hello-world-js-bin": "1.0.0" },
        })
        .to_string(),
    )
    .expect("update member manifest");
    new_pacquet_command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(bin.exists(), "incremental install should restore the peer bin");

    drop((root, mock_instance));
}

/// `peer-scope-host@2` depends on `peer-scope-plugin`, whose peer is
/// `peer-scope-host@^1`. `packages/a` depends on `peer-scope-host@^2`,
/// and both `.` and `packages/b` depend on the plugin directly. Nothing in
/// `packages/b` provides the host, so its plugin gets the auto-installed
/// `peer-scope-host@1.0.0`, not the `2.0.0` from `packages/a`'s subtree.
#[test]
fn a_peer_is_not_borrowed_from_another_importers_subtree() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read workspace settings");
    workspace_yaml.push_str("packages:\n  - packages/*\nresolvePeersFromWorkspaceRoot: false\n");
    fs::write(workspace_yaml_path, workspace_yaml).expect("write workspace settings");
    let write_manifest = |dir: &std::path::Path, name: &str, dependency: &str, range: &str| {
        fs::create_dir_all(dir).expect("create project dir");
        let manifest = serde_json::json!({
            "name": name,
            "version": "1.0.0",
            "dependencies": { dependency: range },
        });
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write manifest");
    };
    write_manifest(&workspace, "root", "@pnpm.e2e/peer-scope-plugin", "^1.0.0");
    write_manifest(&workspace.join("packages/a"), "a", "@pnpm.e2e/peer-scope-host", "^2.0.0");
    write_manifest(&workspace.join("packages/b"), "b", "@pnpm.e2e/peer-scope-plugin", "^1.0.0");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let plugin_of_b = lockfile.importers["packages/b"].dependencies
        .as_ref()
        .and_then(|deps| {
            deps.iter()
                .find(|(name, _)| name.to_string() == "@pnpm.e2e/peer-scope-plugin")
        })
        .map(|(_, dep)| dep.version.to_string())
        .expect("packages/b depends on the plugin");
    assert_eq!(plugin_of_b, "1.0.0(@pnpm.e2e/peer-scope-host@1.0.0)");

    drop((root, mock_instance));
}

/// `peer-diamond-plugin` peer-depends both `peer-diamond-parser` and
/// `peer-diamond-ts`, and `peer-diamond-parser` peer-depends
/// `peer-diamond-ts`. The plugin's parser and its ts must agree: when
/// the plugin resolves `ts@1.0.0`, its parser peer must also be the
/// `ts@1.0.0` instance, not a `ts@2.0.0` parser hoisted at the root.
///
/// This is the scenario behind the pnpm regression in
/// [pnpm/pnpm#12079](https://github.com/pnpm/pnpm/issues/12079). pacquet
/// resolves it consistently by switching from the inherited same-version
/// parser to the node's own child when that inherited parser carries a
/// conflicting peer context.
#[test]
fn peer_shared_through_a_diamond_is_resolved_consistently() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/peer-diamond-ts": "2.0.0",
            "@pnpm.e2e/peer-diamond-parser": "1.0.0",
            "@pnpm.e2e/peer-diamond-app": "1.0.0",
        },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let snapshots = lockfile.snapshots.as_ref().expect("snapshots");
    let consistent = "@pnpm.e2e/peer-diamond-plugin@1.0.0(@pnpm.e2e/peer-diamond-parser@1.0.0(@pnpm.e2e/peer-diamond-ts@1.0.0))(@pnpm.e2e/peer-diamond-ts@1.0.0)";
    let inconsistent = "@pnpm.e2e/peer-diamond-plugin@1.0.0(@pnpm.e2e/peer-diamond-parser@1.0.0(@pnpm.e2e/peer-diamond-ts@2.0.0))";
    assert!(
        snapshots
            .keys()
            .any(|key| key.to_string() == consistent),
        "expected the plugin to share ts@1.0.0 with its parser; lockfile:\n{lockfile:#?}",
    );
    assert!(
        !snapshots
            .keys()
            .map(ToString::to_string)
            .any(|key| key.contains(inconsistent)),
        "the plugin must not be paired with a ts@2.0.0 parser; lockfile:\n{lockfile:#?}",
    );

    drop((root, mock_instance));
}

#[test]
fn transitive_pending_peer_uses_provider_final_suffix_in_lockfile() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/final-peer-a": "1.0.0",
            "@pnpm.e2e/final-peer-c": "1.0.0",
        },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let snapshots = lockfile.snapshots.as_ref().expect("snapshots");
    let expected = "@pnpm.e2e/final-peer-x@1.0.0(@pnpm.e2e/final-peer-b@1.0.0(@pnpm.e2e/final-peer-a@1.0.0(@pnpm.e2e/final-peer-c@1.0.0)))";
    let provisional =
        "@pnpm.e2e/final-peer-x@1.0.0(@pnpm.e2e/final-peer-b@1.0.0(@pnpm.e2e/final-peer-a@1.0.0))";

    assert!(
        snapshots
            .keys()
            .any(|key| key.to_string() == expected),
        "transitive peer must use the provider's final peer suffix; lockfile:\n{lockfile:#?}",
    );
    assert!(
        !snapshots
            .keys()
            .any(|key| key.to_string() == provisional),
        "lockfile must not keep the provider's provisional peer suffix; lockfile:\n{lockfile:#?}",
    );

    drop((root, mock_instance));
}

#[test]
fn peer_dependencies_resolve_from_aliased_subdependencies() {
    let lockfile = install_with_peer_alias_deps(serde_json::json!({
        "@pnpm.e2e/abc-parent-with-aliases": "1.0.0",
    }));

    assert!(
        lockfile
            .snapshots
            .as_ref()
            .expect("snapshots")
            .keys()
            .any(|key| key.to_string() == "@pnpm.e2e/abc@1.0.0(@pnpm.e2e/peer-a@1.0.1)(@pnpm.e2e/peer-b@1.0.0)(@pnpm.e2e/peer-c@1.0.1)"),
        "aliased subdependencies should satisfy abc's peers; lockfile:\n{lockfile:#?}",
    );
}

#[test]
fn peer_dependency_resolves_from_aliased_direct_dependency() {
    let lockfile = install_with_peer_alias_deps(serde_json::json!({
        "peer-a": "npm:@pnpm.e2e/peer-a@1.0.0",
        "@pnpm.e2e/abc": "1.0.0",
    }));

    assert!(
        lockfile.snapshots
            .as_ref()
            .expect("snapshots")
            .keys()
            .any(|key| key.to_string() == "@pnpm.e2e/abc@1.0.0(@pnpm.e2e/peer-a@1.0.0)"),
        "aliased direct dependency should satisfy abc's peer-a; lockfile:\n{lockfile:#?}",
    );
}

#[test]
fn peer_dependency_resolves_from_alias_that_differs_from_real_name() {
    let lockfile = install_with_peer_alias_deps(serde_json::json!({
        "@pnpm.e2e/peer-b": "npm:@pnpm.e2e/peer-a@1.0.0",
        "@pnpm.e2e/abc": "1.0.0",
    }));

    let snapshot_key = "@pnpm.e2e/abc@1.0.0(@pnpm.e2e/peer-a@1.0.0)(@pnpm.e2e/peer-a@1.0.0)";
    let snapshots = lockfile.snapshots.as_ref().expect("snapshots");
    let (_, entry) = snapshots
        .iter()
        .find(|(key, _)| key.to_string() == snapshot_key)
        .unwrap_or_else(|| {
            panic!(
                "abc's snapshot key should keep both peer-a contributions; lockfile:\n{lockfile:#?}",
            )
        });
    let deps = entry.dependencies.as_ref().expect("snapshot dependencies");
    assert_eq!(
        deps.iter()
            .find(|(name, _)| name.to_string() == "@pnpm.e2e/peer-a")
            .map(|(_, dep)| dep.to_string())
            .as_deref(),
        Some("1.0.0"),
        "real peer name should be linked in abc's snapshot dependencies; lockfile:\n{lockfile:#?}",
    );
    assert_eq!(
        deps.iter()
            .find(|(name, _)| name.to_string() == "@pnpm.e2e/peer-b")
            .map(|(_, dep)| dep.to_string())
            .as_deref(),
        Some("@pnpm.e2e/peer-a@1.0.0"),
        "alias peer name should also be linked to the aliased provider; lockfile:\n{lockfile:#?}",
    );
}

#[test]
fn peer_dependency_prefers_highest_version_among_aliases_of_same_package() {
    let lockfile = install_with_peer_alias_deps(serde_json::json!({
        "peer-c3": "npm:@pnpm.e2e/peer-c@1.0.0",
        "peer-c2": "npm:@pnpm.e2e/peer-c@1.0.1",
        "peer-c1": "npm:@pnpm.e2e/peer-c@2.0.0",
        "@pnpm.e2e/abc": "1.0.0",
    }));

    assert!(
        lockfile.snapshots
            .as_ref()
            .expect("snapshots")
            .keys()
            .any(|key| key.to_string() == "@pnpm.e2e/abc@1.0.0(@pnpm.e2e/peer-c@2.0.0)"),
        "highest aliased peer-c version should satisfy abc's peer-c; lockfile:\n{lockfile:#?}",
    );
}

#[test]
fn peer_dependency_prefers_non_aliased_provider_over_alias() {
    let lockfile = install_with_peer_alias_deps(serde_json::json!({
        "@pnpm.e2e/peer-c": "1.0.0",
        "peer-c": "npm:@pnpm.e2e/peer-c@2.0.0",
        "@pnpm.e2e/abc": "1.0.0",
    }));

    assert!(
        lockfile.snapshots
            .as_ref()
            .expect("snapshots")
            .keys()
            .any(|key| key.to_string() == "@pnpm.e2e/abc@1.0.0(@pnpm.e2e/peer-c@1.0.0)"),
        "non-aliased peer-c should win over the aliased provider; lockfile:\n{lockfile:#?}",
    );
}

/// Adding a dependent to a manifest whose aliased peer providers are
/// already in the lockfile must bind the peer the same way a fresh
/// install of the full manifest does.
#[test]
fn peer_dependency_binds_the_same_when_added_to_an_existing_lockfile() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str("autoInstallPeers: false\n");
    workspace_yaml.push_str("strictPeerDependencies: false\n");
    workspace_yaml.push_str("peersSuffixMaxLength: 1000\n");
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": {
            "peer-c3": "npm:@pnpm.e2e/peer-c@1.0.0",
            "peer-c2": "npm:@pnpm.e2e/peer-c@1.0.1",
            "peer-c1": "npm:@pnpm.e2e/peer-c@2.0.0",
        } })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": {
            "peer-c3": "npm:@pnpm.e2e/peer-c@1.0.0",
            "peer-c2": "npm:@pnpm.e2e/peer-c@1.0.1",
            "peer-c1": "npm:@pnpm.e2e/peer-c@2.0.0",
            "@pnpm.e2e/abc": "1.0.0",
        } })
        .to_string(),
    )
    .expect("rewrite package.json");
    bump_mtime(&workspace.join("package.json"));
    new_pacquet_command(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert!(
        lockfile.snapshots
            .as_ref()
            .expect("snapshots")
            .keys()
            .any(|key| key.to_string() == "@pnpm.e2e/abc@1.0.0(@pnpm.e2e/peer-c@2.0.0)"),
        "re-resolving with a lockfile must bind the same provider as a fresh install; lockfile:\n{lockfile:#?}",
    );

    drop((root, mock_instance));
}

#[test]
fn peer_dependency_prefers_highest_aliased_subdependency_version() {
    let lockfile = install_with_peer_alias_deps(serde_json::json!({
        "@pnpm.e2e/abc-parent-with-aliases-of-same-pkg": "1.0.0",
    }));

    assert!(
        lockfile.snapshots
            .as_ref()
            .expect("snapshots")
            .keys()
            .any(|key| key.to_string() == "@pnpm.e2e/abc@1.0.0(@pnpm.e2e/peer-c@2.0.0)"),
        "highest aliased peer-c subdependency should satisfy abc's peer-c; lockfile:\n{lockfile:#?}",
    );
}

/// `resolutionMode: highest` (the default) resolves a direct dependency
/// to the highest version satisfying its range. `@pnpm.e2e/foo`
/// publishes `100.0.0` and `100.1.0`; `^100.0.0` therefore lands on
/// `100.1.0`.
#[test]
fn resolution_mode_highest_picks_highest_direct_version() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": { "@pnpm.e2e/foo": "^100.0.0" },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let pnpm_dir = workspace.join("node_modules/.pnpm");
    assert!(
        pnpm_dir.join("@pnpm.e2e+foo@100.1.0").exists(),
        "highest mode must resolve ^100.0.0 to 100.1.0",
    );
    assert!(!pnpm_dir.join("@pnpm.e2e+foo@100.0.0").exists());

    drop((root, mock_instance));
}

/// `resolutionMode: lowest-direct` resolves a direct dependency to the
/// lowest version satisfying its range. With `@pnpm.e2e/foo` at
/// `100.0.0` / `100.1.0`, `^100.0.0` lands on `100.0.0`, the opposite
/// of the default. Proves the setting flows from `pnpm-workspace.yaml`
/// through the config layer into the resolver's version pick.
///
/// `minimumReleaseAge: 0` disables the maturity cutoff for this test:
/// while a cutoff is active the picker prefers the highest mature
/// version regardless of `resolutionMode`, so the lowest-version pick
/// would be masked.
#[test]
fn resolution_mode_lowest_direct_picks_lowest_direct_version() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let mut existing = fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml");
    existing.push_str("resolutionMode: lowest-direct\nminimumReleaseAge: 0\n");
    fs::write(&workspace_yaml, existing).expect("write pnpm-workspace.yaml");

    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": { "@pnpm.e2e/foo": "^100.0.0" },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let pnpm_dir = workspace.join("node_modules/.pnpm");
    assert!(
        pnpm_dir.join("@pnpm.e2e+foo@100.0.0").exists(),
        "lowest-direct mode must resolve ^100.0.0 to 100.0.0",
    );
    assert!(!pnpm_dir.join("@pnpm.e2e+foo@100.1.0").exists());

    drop((root, mock_instance));
}

/// `minimumReleaseAge` narrows the versions on offer to the mature ones;
/// it does not say which end of what is left to take, which is what
/// `resolutionMode` says. The pair has to keep working together, since
/// `minimumReleaseAge` is on by default.
#[test]
fn resolution_mode_lowest_direct_applies_under_a_minimum_release_age() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let mut existing = fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml");
    existing.push_str("resolutionMode: lowest-direct\nminimumReleaseAge: 1\n");
    fs::write(&workspace_yaml, existing).expect("write pnpm-workspace.yaml");

    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": { "@pnpm.e2e/foo": "^100.0.0" },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let pnpm_dir = workspace.join("node_modules/.pnpm");
    assert!(
        pnpm_dir.join("@pnpm.e2e+foo@100.0.0").exists(),
        "lowest-direct must still resolve ^100.0.0 to 100.0.0 when a release age is configured",
    );
    assert!(!pnpm_dir.join("@pnpm.e2e+foo@100.1.0").exists());

    drop((root, mock_instance));
}

/// `time-based` picks the lowest satisfying version for a direct
/// dependency too, so it has to survive a release-age cutoff the same way
/// `lowest-direct` does.
#[test]
fn resolution_mode_time_based_applies_under_a_minimum_release_age() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let mut existing = fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml");
    existing.push_str("resolutionMode: time-based\nminimumReleaseAge: 1\n");
    fs::write(&workspace_yaml, existing).expect("write pnpm-workspace.yaml");

    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": { "@pnpm.e2e/foo": "^100.0.0" },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let pnpm_dir = workspace.join("node_modules/.pnpm");
    assert!(
        pnpm_dir.join("@pnpm.e2e+foo@100.0.0").exists(),
        "time-based must still resolve ^100.0.0 to 100.0.0 when a release age is configured",
    );
    assert!(!pnpm_dir.join("@pnpm.e2e+foo@100.1.0").exists());

    drop((root, mock_instance));
}

/// A hoisted (auto-installed) peer is not a dependency the user
/// declared, so the direct-dep pick of `lowest-direct` must not apply
/// to it even though it installs at the importer level.
#[test]
fn resolution_mode_lowest_direct_resolves_hoisted_peers_to_highest() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let mut existing = fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml");
    existing.push_str(
        "resolutionMode: lowest-direct\nminimumReleaseAge: 0\nautoInstallPeers: true\n",
    );
    fs::write(&workspace_yaml, existing).expect("write pnpm-workspace.yaml");

    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": { "@pnpm.e2e/abc-parent-with-missing-peers": "1.0.0" },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let pnpm_dir = workspace.join("node_modules/.pnpm");
    assert!(
        pnpm_dir.join("@pnpm.e2e+peer-a@1.0.1").exists(),
        "the hoisted peer must resolve to the highest satisfying version under lowest-direct",
    );
    assert!(!pnpm_dir.join("@pnpm.e2e+peer-a@1.0.0").exists());

    drop((root, mock_instance));
}

/// `time-based` shares the hoisted-peer rule with `lowest-direct`: the
/// hoist resolves like a transitive dep, highest satisfying, under the
/// subdep publish-date cutoff.
#[test]
fn resolution_mode_time_based_resolves_hoisted_peers_to_highest() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let mut existing = fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml");
    existing.push_str("resolutionMode: time-based\nminimumReleaseAge: 0\nautoInstallPeers: true\n");
    fs::write(&workspace_yaml, existing).expect("write pnpm-workspace.yaml");

    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": { "@pnpm.e2e/abc-parent-with-missing-peers": "1.0.0" },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let pnpm_dir = workspace.join("node_modules/.pnpm");
    assert!(
        pnpm_dir.join("@pnpm.e2e+peer-a@1.0.1").exists(),
        "the hoisted peer must resolve to the highest satisfying version under time-based",
    );
    assert!(!pnpm_dir.join("@pnpm.e2e+peer-a@1.0.0").exists());

    drop((root, mock_instance));
}

/// Dropping `time:` would lose the publish dates a re-resolve falls back
/// on when the registry's abbreviated metadata carries none, changing the
/// cutoff every subdependency is resolved under.
#[test]
fn time_based_install_records_and_preserves_the_lockfile_time_section() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml = workspace.join("pnpm-workspace.yaml");
    let mut existing = fs::read_to_string(&workspace_yaml).expect("read pnpm-workspace.yaml");
    existing.push_str("resolutionMode: time-based\nminimumReleaseAge: 0\n");
    fs::write(&workspace_yaml, existing).expect("write pnpm-workspace.yaml");

    let manifest_path = workspace.join("package.json");
    let package_json_content = serde_json::json!({
        "dependencies": { "@pnpm.e2e/foo": "^100.0.0" },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let recorded =
        read_lockfile(&lockfile_path).time.expect("a time-based install records `time:`");
    assert_eq!(
        recorded.keys().collect::<Vec<_>>(),
        ["@pnpm.e2e/foo@100.0.0"],
        "only the direct dependency's publish date is recorded: {recorded:?}",
    );

    new_pacquet_command(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(read_lockfile(&lockfile_path).time.as_ref(), Some(&recorded));

    drop((root, mock_instance));
}

/// `@pnpm.e2e/abc-parent-with-ab@1.0.0` transitively peer-depends on
/// `@pnpm.e2e/peer-c` (through its `@pnpm.e2e/abc` dependency). A diamond
/// reaches it in two compatible peer contexts: the root supplies
/// `peer-c@2.0.0` directly, while `@pnpm.e2e/abc-grand-parent-with-c` supplies
/// its own `peer-c@^1.0.0`. The root's exact `abc-parent-with-ab@1.0.0` pin
/// seeds preferred versions so the grand-parent's `^1.0.0` resolves to the
/// same `1.0.0`, leaving two distinct peer-suffixed snapshots.
///
/// The first install records both. The second install adds a new dep, which
/// defeats the up-to-date short-circuit so the writable fresh-lockfile path
/// re-resolves the tree against the prior lockfile, reusing
/// `abc-parent-with-ab` in both contexts via the lockfile-reuse path. That
/// reuse must preserve both contexts instead of collapsing the two
/// occurrences onto one (bare) snapshot.
#[test]
fn compatible_existing_peer_contexts_survive_writable_lockfile_regeneration() {
    // The binary is re-spawned per install via `new_pacquet_command`, so the
    // `CommandTempCwd::pacquet` builder is not used here.
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    // The root pins `abc-parent-with-ab@1.0.0` (the root's peer-c@2.0.0
    // context) and also pulls in `abc-grand-parent-with-c`, which depends on
    // `abc-parent-with-ab@^1.0.0` plus its own `peer-c@^1.0.0` (the nested
    // peer-c@1.x context). The root's exact `1.0.0` pin seeds preferred
    // versions so the grand-parent's `^1.0.0` resolves to the same `1.0.0`,
    // giving two compatible peer contexts of the same `abc-parent-with-ab`.
    let install_with = |deps: serde_json::Value| {
        fs::write(
            workspace.join("package.json"),
            serde_json::json!({ "dependencies": deps }).to_string(),
        )
        .expect("write package.json");
        new_pacquet_command(&workspace)
            .with_arg("install")
            .assert()
            .success();
    };

    let root_context = "@pnpm.e2e/abc-parent-with-ab@1.0.0(@pnpm.e2e/peer-c@2.0.0)";
    let nested_context_prefix = "@pnpm.e2e/abc-parent-with-ab@1.0.0(@pnpm.e2e/peer-c@1.";

    eprintln!("First install: records both peer-c contexts...");
    install_with(serde_json::json!({
        "@pnpm.e2e/abc-grand-parent-with-c": "1.0.0",
        "@pnpm.e2e/peer-c": "2.0.0",
        "@pnpm.e2e/abc-parent-with-ab": "1.0.0",
    }));

    let first = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let first_snapshots = first.snapshots.as_ref().expect("first snapshots");
    assert!(
        first_snapshots
            .keys()
            .map(ToString::to_string)
            .any(|key| key.starts_with(nested_context_prefix))
            && first_snapshots
                .keys()
                .any(|key| key.to_string() == root_context),
        "first install must record both peer-c contexts; lockfile:\n{first:#?}",
    );

    // Add a genuinely new dep. This defeats the up-to-date short-circuit, so
    // the writable fresh-lockfile resolution path runs and re-resolves the
    // tree against the prior lockfile, `abc-parent-with-ab` is reused in both
    // peer contexts via the lockfile-reuse path while only the new dep
    // resolves fresh.
    eprintln!("Second install re-resolves with the lockfile and must keep both contexts...");
    install_with(serde_json::json!({
        "@pnpm.e2e/abc-grand-parent-with-c": "1.0.0",
        "@pnpm.e2e/peer-c": "2.0.0",
        "@pnpm.e2e/abc-parent-with-ab": "1.0.0",
        "@pnpm.e2e/foo": "100.0.0",
    }));

    let second = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    assert!(
        second.snapshots
            .as_ref()
            .expect("second snapshots")
            .keys()
            .map(ToString::to_string)
            .any(|key| key.starts_with(nested_context_prefix)),
        "reuse must preserve the nested peer-c@1.x context; lockfile:\n{second:#?}",
    );
    assert!(
        second.snapshots
            .as_ref()
            .expect("second snapshots")
            .keys()
            .any(|key| key.to_string() == root_context),
        "reuse must preserve the root peer-c@2.0.0 context; lockfile:\n{second:#?}",
    );

    drop((root, mock_instance));
}

/// `frozenLockfile: true` in `pnpm-workspace.yaml` drives the same
/// headless install `--frozen-lockfile` does, and `--no-frozen-lockfile`
/// overrides it back off.
#[test]
fn frozen_lockfile_accepts_a_peer_package_extensions_injected() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str(concat!(
        "autoInstallPeers: true\n",
        "packageExtensions:\n",
        "  root:\n",
        "    peerDependencies:\n",
        "      '@pnpm.e2e/foo': ^100.0.0\n",
    ));
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "version": "1.0.0" }).to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    // The extension made `@pnpm.e2e/foo` a peer of the project, so
    // `autoInstallPeers` recorded it as a dependency of the importer. The
    // freshness check has to see the same peer, or it reads that entry as a
    // dependency the manifest dropped.
    let wanted = pnpm_lockfile::Lockfile::load_wanted_from_dir(&workspace)
        .expect("load wanted lockfile")
        .expect("wanted lockfile");
    assert!(
        wanted.importers["."].dependencies
            .as_ref()
            .is_some_and(|dependencies| dependencies.contains_key(
                &"@pnpm.e2e/foo".parse().expect("alias")
            )),
        "the injected peer is auto-installed into the importer",
    );

    new_pacquet_command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    drop((root, mock_instance));
}

/// `@pnpm.e2e/has-optional-peer-also-in-deps` depends on
/// `@pnpm.e2e/bravo-dep@1.0.0` and also declares it as an optional peer,
/// the shape vite uses for `lightningcss`.
/// Covers <https://github.com/pnpm/pnpm/issues/8912>.
fn assert_optional_peer_also_in_deps_is_installed(auto_install_peers: bool) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str(if auto_install_peers {
        "autoInstallPeers: true\n"
    } else {
        "autoInstallPeers: false\n"
    });
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    let manifest_path = workspace.join("package.json");
    fs::write(
        &manifest_path,
        serde_json::json!({ "dependencies": {
            "@pnpm.e2e/has-optional-peer-also-in-deps": "1.0.0",
        } })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    let slot = "node_modules/.pnpm/@pnpm.e2e+has-optional-peer-also-in-deps@1.0.0";
    let dependency = workspace.join(slot).join("node_modules/@pnpm.e2e/bravo-dep");
    assert!(dependency.exists(), "{dependency:?} must be installed");
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    assert_eq!(
        snapshot_dependencies(&lockfile_path),
        ["@pnpm.e2e/bravo-dep 1.0.0"],
        "the snapshot must keep the dependency at its own range",
    );
    let lockfile = read_lockfile(&lockfile_path);
    let metadata = &lockfile.packages.as_ref().expect("packages")
        [&"@pnpm.e2e/has-optional-peer-also-in-deps@1.0.0".parse().expect("package key")];
    assert_eq!(
        metadata.peer_dependencies
            .as_ref()
            .and_then(|peers| peers.get("@pnpm.e2e/bravo-dep")),
        Some(&"^1.0.0".to_string()),
        "the package entry records the peer the dependency supplies in this scope",
    );

    fs::write(
        &manifest_path,
        serde_json::json!({ "dependencies": {
            "@pnpm.e2e/has-optional-peer-also-in-deps": "1.0.0",
            "is-negative": "1.0.0",
        } })
        .to_string(),
    )
    .expect("rewrite package.json");
    bump_mtime(&manifest_path);
    new_pacquet_command(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(
        snapshot_dependencies(&lockfile_path),
        ["@pnpm.e2e/bravo-dep 1.0.0"],
        "a resolve that reuses the lockfile must keep the dependency",
    );
    assert!(dependency.exists(), "{dependency:?} must stay installed");

    drop((root, mock_instance));
}

fn snapshot_dependencies(lockfile_path: &std::path::Path) -> Vec<String> {
    let lockfile = read_lockfile(lockfile_path);
    let (_, snapshot) = lockfile.snapshots
        .iter()
        .flatten()
        .find(|(key, _)| key.to_string() == "@pnpm.e2e/has-optional-peer-also-in-deps@1.0.0")
        .expect("the lockfile records has-optional-peer-also-in-deps");
    snapshot.dependencies
        .iter()
        .flatten()
        .map(|(alias, reference)| format!("{alias} {reference}"))
        .collect()
}

#[test]
fn optional_peer_also_in_deps_is_installed_with_auto_install_peers() {
    assert_optional_peer_also_in_deps_is_installed(true);
}

#[test]
fn optional_peer_also_in_deps_is_installed_without_auto_install_peers() {
    assert_optional_peer_also_in_deps_is_installed(false);
}

/// `@pnpm.e2e/has-optional-peer-also-in-deps` is first reached through
/// `…-grandparent > …-parent`, where `@pnpm.e2e/bravo-dep` is not in scope.
/// Hoisting the optional peers of
/// `@pnpm.e2e/peers-of-has-optional-peer-also-in-deps-parent` reaches it
/// again, shallower, with `@pnpm.e2e/bravo-dep` in scope, and that
/// occurrence decides that `@pnpm.e2e/bravo-dep` is supplied as a peer.
/// Covers <https://github.com/pnpm/pnpm/issues/16901>.
#[test]
fn optional_peer_also_in_deps_is_kept_when_a_hoisted_parent_owns_its_children() {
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
        serde_json::json!({ "dependencies": {
            "@pnpm.e2e/has-optional-peer-also-in-deps-grandparent": "1.0.0",
            "@pnpm.e2e/peers-of-has-optional-peer-also-in-deps-parent": "1.0.0",
        } })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    assert_has_optional_peer_also_in_deps_takes_bravo_dep_as_peer(&workspace);

    drop((root, mock_instance));
}

/// The graph of
/// [`optional_peer_also_in_deps_is_kept_when_a_hoisted_parent_owns_its_children`],
/// installed in two steps. The first lockfile records
/// `@pnpm.e2e/bravo-dep` as a dependency of
/// `@pnpm.e2e/has-optional-peer-also-in-deps`, and the second install
/// must reach the same lockfile as the one-step install.
/// Covers <https://github.com/pnpm/pnpm/issues/16901>.
#[test]
fn optional_peer_also_in_deps_is_resplit_when_a_hoisted_parent_owns_locked_children() {
    assert_two_step_install_takes_bravo_dep_as_peer(
        "@pnpm.e2e/has-optional-peer-also-in-deps-grandparent",
        "@pnpm.e2e/peers-of-has-optional-peer-also-in-deps-parent",
    );
}

/// `@pnpm.e2e/has-optional-peer-also-in-deps` is reached at the same depth
/// through `…-a` and `…-b`. Only `…-b` provides `@pnpm.e2e/bravo-dep`
/// already, and `…-a` sorts first, so its path decides the split.
#[test]
fn optional_peer_also_in_deps_is_resplit_by_its_deciding_path_among_equal_depths() {
    assert_two_step_install_takes_bravo_dep_as_peer(
        "@pnpm.e2e/split-tie-root",
        "@pnpm.e2e/peers-of-split-tie-parent",
    );
}

/// Installs `first`, then adds `added`, and checks that the lockfile
/// gives `@pnpm.e2e/has-optional-peer-also-in-deps` `@pnpm.e2e/bravo-dep`
/// as a peer, as installing both at once does.
fn assert_two_step_install_takes_bravo_dep_as_peer(first: &str, added: &str) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let manifest_path = workspace.join("package.json");
    fs::write(
        &manifest_path,
        serde_json::json!({ "dependencies": { first: "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    fs::write(
        &manifest_path,
        serde_json::json!({ "dependencies": { first: "1.0.0", added: "1.0.0" } }).to_string(),
    )
    .expect("rewrite package.json");
    bump_mtime(&manifest_path);
    new_pacquet_command(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert_has_optional_peer_also_in_deps_takes_bravo_dep_as_peer(&workspace);

    drop((root, mock_instance));
}

fn assert_has_optional_peer_also_in_deps_takes_bravo_dep_as_peer(workspace: &std::path::Path) {
    let lockfile = read_lockfile(&workspace.join("pnpm-lock.yaml"));
    let snapshots: Vec<_> = lockfile.snapshots
        .iter()
        .flatten()
        .filter(|(key, _)| key.to_string().starts_with("@pnpm.e2e/has-optional-peer-also-in-deps@"))
        .map(|(key, snapshot)| {
            let optional_dependencies: Vec<String> = snapshot
                .optional_dependencies
                .iter()
                .flatten()
                .map(|(alias, reference)| format!("{alias} {reference}"))
                .collect();
            (key.to_string(), optional_dependencies)
        })
        .collect();
    assert_eq!(
        snapshots,
        [(
            "@pnpm.e2e/has-optional-peer-also-in-deps@1.0.0(@pnpm.e2e/bravo-dep@1.0.0)".to_string(),
            vec!["@pnpm.e2e/bravo-dep 1.0.0".to_string()],
        )],
    );
}

/// Older pnpm versions resolved the optional peer of
/// `@pnpm.e2e/has-optional-peer-range-also-in-deps` to its parent's
/// `npm:` alias of `@pnpm.e2e/foo@1.2.0`. Changing overrides re-resolves
/// the tree, and the dependency must not be looked up as
/// `@pnpm.e2e/bravo-dep@1.2.0`, which does not exist.
/// Covers <https://github.com/pnpm/pnpm/issues/16654>.
#[test]
fn changing_overrides_re_resolves_a_dependency_locked_to_an_aliased_optional_peer() {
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
        serde_json::json!({ "dependencies": {
            "@pnpm.e2e/aliases-optional-peer-of-dep": "1.0.0",
        } })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let child = "@pnpm.e2e/has-optional-peer-range-also-in-deps@1.0.0";
    let peers_suffix = "(@pnpm.e2e/foo@1.2.0)";
    let child_key: pnpm_lockfile::PackageKey = child.parse().expect("child key");
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut lockfile = read_lockfile(&lockfile_path);
    let fresh_dependencies = lockfile.snapshots
        .as_ref()
        .expect("snapshots")
        .get(&child_key)
        .and_then(|entry| entry.dependencies.clone());
    assert!(fresh_dependencies.is_some(), "the fresh resolve records the dependency");
    let child_meta = lockfile.packages
        .as_mut()
        .expect("packages")
        .get_mut(&child_key)
        .expect("child package");
    child_meta.peer_dependencies =
        Some(std::iter::once(("@pnpm.e2e/bravo-dep".to_string(), "^1.0.0".to_string())).collect());
    child_meta.peer_dependencies_meta = Some(
        std::iter::once((
            "@pnpm.e2e/bravo-dep".to_string(),
            pnpm_lockfile::PeerDependencyMeta { optional: true },
        ))
        .collect(),
    );
    let snapshots = lockfile.snapshots.as_mut().expect("snapshots");
    snapshots.remove(&child_key);
    snapshots.insert(
        format!("{child}{peers_suffix}").parse().expect("peer key"),
        pnpm_lockfile::SnapshotEntry {
            optional_dependencies: Some(
                std::iter::once((
                    "@pnpm.e2e/bravo-dep".parse().expect("pkg name"),
                    serde_json::from_value(serde_json::json!("@pnpm.e2e/foo@1.2.0"))
                        .expect("dep ref"),
                ))
                .collect(),
            ),
            ..Default::default()
        },
    );
    snapshots
        .get_mut(
            &"@pnpm.e2e/aliases-optional-peer-of-dep@1.0.0"
                .parse::<pnpm_lockfile::PackageKey>()
                .expect("parent key"),
        )
        .expect("parent snapshot")
        .dependencies
        .as_mut()
        .expect("parent dependencies")
        .insert(
            "@pnpm.e2e/has-optional-peer-range-also-in-deps".parse().expect("pkg name"),
            serde_json::from_value(serde_json::json!(format!("1.0.0{peers_suffix}")))
                .expect("dep ref"),
        );
    lockfile
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("write pnpm-lock.yaml");

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str("overrides:\n  '@pnpm.e2e/bar@<100': 100.0.0\n");
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");
    new_pacquet_command(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    assert_eq!(
        read_lockfile(&lockfile_path).snapshots
            .as_ref()
            .expect("snapshots")
            .get(&child_key)
            .and_then(|entry| entry.dependencies.clone()),
        fresh_dependencies,
    );

    drop((root, mock_instance));
}

/// A package declaring a dependency also as an optional peer had been
/// recorded peer-resolved in an earlier lockfile. Re-resolving one of its
/// parents retains the dependency on the peerless snapshot instead of
/// leaving it empty.
/// Covers <https://github.com/pnpm/pnpm/issues/17161>.
#[test]
fn re_resolving_one_parent_keeps_dependency_that_is_also_optional_peer() {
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
        serde_json::json!({ "dependencies": {
            "@pnpm.e2e/has-optional-peer-also-in-deps-parent": "1.0.0",
        } })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let child = "@pnpm.e2e/has-optional-peer-also-in-deps@1.0.0";
    let peers_suffix = "(@pnpm.e2e/bravo-dep@1.0.0)";
    let child_key: pnpm_lockfile::PackageKey = child.parse().expect("child key");
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut lockfile = read_lockfile(&lockfile_path);
    let snapshots = lockfile.snapshots.as_mut().expect("snapshots map");
    snapshots.remove(&child_key);
    snapshots.insert(
        format!("{child}{peers_suffix}").parse().expect("peer key"),
        pnpm_lockfile::SnapshotEntry {
            optional_dependencies: Some(
                std::iter::once((
                    "@pnpm.e2e/bravo-dep".parse().expect("pkg name"),
                    serde_json::from_value(serde_json::json!("1.0.0")).expect("dep ref"),
                ))
                .collect(),
            ),
            ..Default::default()
        },
    );
    let parent_key: pnpm_lockfile::PackageKey =
        "@pnpm.e2e/has-optional-peer-also-in-deps-parent@1.0.0".parse().expect("parent key");
    snapshots
        .get_mut(&parent_key)
        .expect("parent snapshot")
        .dependencies
        .as_mut()
        .expect("parent dependencies")
        .insert(
            "@pnpm.e2e/has-optional-peer-also-in-deps".parse().expect("pkg name"),
            serde_json::from_value(serde_json::json!(format!("1.0.0{peers_suffix}")))
                .expect("dep ref"),
        );
    lockfile
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("write pnpm-lock.yaml");

    // Frozen lockfile accepts this peer-resolved shape
    new_pacquet_command(&workspace)
        .with_args(["install", "--frozen-lockfile", "--lockfile-only"])
        .assert()
        .success();

    // Re-resolve by adding another dependency
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": {
            "@pnpm.e2e/has-optional-peer-also-in-deps-parent": "1.0.0",
            "@pnpm.e2e/foo": "100.0.0",
        } })
        .to_string(),
    )
    .expect("rewrite package.json");
    new_pacquet_command(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let updated = read_lockfile(&lockfile_path);
    let updated_snapshots = updated.snapshots.as_ref().expect("snapshots");
    let snapshot = &updated_snapshots[&child_key];
    assert_eq!(
        snapshot.dependencies
            .as_ref()
            .and_then(|deps| deps.get(&"@pnpm.e2e/bravo-dep".parse().unwrap()))
            .map(ToString::to_string)
            .as_deref(),
        Some("1.0.0"),
        "re-resolving retains the dependency on peerless snapshot; got snapshot: {snapshot:#?}",
    );
    assert_eq!(
        updated_snapshots[&parent_key].dependencies
            .as_ref()
            .and_then(|deps| {
                deps.iter()
                    .find(|(k, _)| k.to_string() == "@pnpm.e2e/has-optional-peer-also-in-deps")
            })
            .map(|(_, v)| v.to_string())
            .as_deref(),
        Some("1.0.0"),
    );

    drop((root, mock_instance));
}

/// A lockfile from an earlier pnpm can bind a project's required peer to a
/// provider that only another project installs. Resolving it again leaves
/// the peer unbound.
#[test]
fn a_locked_peer_that_another_project_supplied_is_dropped_on_resolution() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read workspace settings");
    workspace_yaml.push_str(
        "packages:\n  - packages/*\nautoInstallPeers: false\nresolvePeersFromWorkspaceRoot: false\n",
    );
    fs::write(workspace_yaml_path, workspace_yaml).expect("write workspace settings");
    for (dir, name, dependency) in [
        (workspace.clone(), "root", None),
        (workspace.join("packages/a"), "a", Some("@pnpm.e2e/peer-scope-host")),
        (workspace.join("packages/b"), "b", Some("@pnpm.e2e/peer-scope-plugin")),
    ] {
        fs::create_dir_all(&dir).expect("create project dir");
        let dependencies = dependency
            .map(|dependency| serde_json::json!({ dependency: "1.0.0" }))
            .unwrap_or_default();
        let manifest =
            serde_json::json!({ "name": name, "version": "1.0.0", "dependencies": dependencies });
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write manifest");
    }
    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut lockfile = read_lockfile(&lockfile_path);
    lockfile.lockfile_version = pnpm_lockfile::LockfileFormat::V9.version();
    lockfile
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("save the lockfile in the v9 format");
    let text = fs::read_to_string(&lockfile_path).expect("read lockfile");
    let bound = "1.0.0(@pnpm.e2e/peer-scope-host@1.0.0)";
    let plugin_of_b = text.find("  packages/b:").expect("packages/b importer");
    let version_offset =
        plugin_of_b + text[plugin_of_b..].find("version: 1.0.0\n").expect("version of the plugin");
    let mut edited = format!(
        "{}version: {bound}\n{}",
        &text[..version_offset],
        &text[version_offset + "version: 1.0.0\n".len()..],
    );
    let unbound_snapshot = "  '@pnpm.e2e/peer-scope-plugin@1.0.0': {}\n";
    assert!(edited.contains(unbound_snapshot), "{edited}");
    edited = edited.replace(
        unbound_snapshot,
        &format!(
            "  '@pnpm.e2e/peer-scope-plugin@{bound}':\n    dependencies:\n      '@pnpm.e2e/peer-scope-host': 1.0.0\n",
        ),
    );
    fs::write(&lockfile_path, edited).expect("write the edited lockfile");
    assert_eq!(plugin_version_of_b(&lockfile_path), bound);

    new_pacquet_command(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let after = fs::read_to_string(&lockfile_path).unwrap();
    assert_eq!(plugin_version_of_b(&lockfile_path), "1.0.0", "{after}");
    drop((root, mock_instance));
}

fn plugin_version_of_b(lockfile_path: &std::path::Path) -> String {
    let lockfile = read_lockfile(lockfile_path);
    lockfile.importers["packages/b"].dependencies
        .as_ref()
        .and_then(|deps| {
            deps.iter()
                .find(|(name, _)| name.to_string() == "@pnpm.e2e/peer-scope-plugin")
        })
        .map(|(_, dep)| dep.version.to_string())
        .expect("packages/b depends on the plugin")
}
