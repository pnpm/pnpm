use super::{
    assert_merged_conflicted_lockfile,
    flatten_report,
    new_pacquet_command,
    write_conflicted_lockfile_fixture,
    write_required_incompatible_engine_fixture,
};
#[cfg(unix)]
use super::{
    enable_gvs_in_workspace_yaml,
    set_dir_modes,
};
use assert_cmd::{
    assert::OutputAssertExt,
    cargo::CommandCargoExt,
};
use command_extra::CommandExtra;
use pnpm_store_dir::STORE_VERSION;
#[cfg(unix)]
use pnpm_testing_utils_registry::fs::is_symlink_or_junction;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fixtures::{
        BIG_LOCKFILE,
        BIG_MANIFEST,
    },
};
use std::{
    fs,
    fs::OpenOptions,
    io::Write,
};

#[test]
fn install_merges_git_conflicts_and_keeps_the_locked_version() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_conflicted_lockfile_fixture(&workspace);

    let output = new_pacquet_command(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert_merged_conflicted_lockfile(
        &workspace,
        &String::from_utf8_lossy(&output.get_output().stdout),
    );

    drop((root, mock_instance));
}

/// `--frozen-lockfile`, its default on CI, and `pnpm ci` all refuse a
/// conflicted lockfile before touching the project.
#[test]
fn frozen_installs_refuse_git_conflicts() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let conflicted = write_conflicted_lockfile_fixture(&workspace);
    let marker = workspace.join("node_modules/keep-marker.txt");
    fs::create_dir_all(workspace.join("node_modules")).expect("create node_modules");
    fs::write(&marker, "keep").expect("write marker");

    for (args, ci) in [
        (&["install", "--frozen-lockfile"][..], "false"),
        (&["install"][..], "true"),
        (&["ci"][..], "false"),
    ] {
        eprintln!("args: {args:?}, CI: {ci}");
        let output = new_pacquet_command(&workspace)
            .with_env("PNPM_CONFIG_CI", ci)
            .with_args(args)
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&output.get_output().stderr);
        eprintln!("STDERR:\n{stderr}");
        assert!(stderr.contains("ERR_PNPM_LOCKFILE_MERGE_CONFLICT"));
        assert!(stderr.contains("--no-frozen-lockfile"));
        assert_eq!(
            fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile"),
            conflicted,
        );
        assert!(marker.exists(), "node_modules must be left alone");
        assert!(!workspace.join("node_modules/.pnpm").exists(), "nothing may be installed");
    }

    let output = new_pacquet_command(&workspace)
        .with_env("PNPM_CONFIG_CI", "true")
        .with_args(["install", "--no-frozen-lockfile"])
        .assert()
        .success();
    assert_merged_conflicted_lockfile(
        &workspace,
        &String::from_utf8_lossy(&output.get_output().stdout),
    );

    drop((root, mock_instance));
}

#[test]
fn fix_lockfile_merges_git_conflicts() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_conflicted_lockfile_fixture(&workspace);

    let output = new_pacquet_command(&workspace)
        .with_args(["install", "--fix-lockfile", "--lockfile-only"])
        .assert()
        .success();

    assert_merged_conflicted_lockfile(
        &workspace,
        &String::from_utf8_lossy(&output.get_output().stdout),
    );

    drop((root, mock_instance));
}

/// <https://github.com/pnpm/pnpm/issues/16618>
#[test]
fn fix_lockfile_repairs_an_importer_reference_with_no_snapshot() {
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
        serde_json::json!({ "dependencies": { "is-positive": "^3.0.0" } }).to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let locked = fs::read_to_string(&lockfile_path).expect("read lockfile");
    assert!(locked.contains("        version: 3.1.0\n"), "{locked}");
    fs::write(
        &lockfile_path,
        locked.replace("        version: 3.1.0\n", "        version: 3.0.0\n"),
    )
    .expect("write lockfile with a dangling importer reference");

    new_pacquet_command(&workspace)
        .with_args(["install", "--fix-lockfile", "--lockfile-only"])
        .assert()
        .success();

    let repaired = pnpm_lockfile::Lockfile::load_from_path(&lockfile_path)
        .expect("load repaired lockfile")
        .expect("repaired lockfile");
    repaired.verify_importer_snapshot_links().expect("every importer reference has a snapshot");
    assert!(
        fs::read_to_string(&lockfile_path)
            .expect("read repaired lockfile")
            .contains("        version: 3.1.0\n"),
    );

    drop((root, mock_instance));
}

#[test]
fn fix_lockfile_regenerates_broken_metadata_without_changing_locked_versions() {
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
            "dependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let original = pnpm_lockfile::Lockfile::load_from_path(&lockfile_path)
        .expect("load original lockfile")
        .expect("original lockfile");
    let original_package_keys = original.packages
        .as_ref()
        .expect("original packages")
        .keys()
        .cloned()
        .collect::<std::collections::HashSet<_>>();
    let original_snapshot_keys = original.snapshots
        .as_ref()
        .expect("original snapshots")
        .keys()
        .cloned()
        .collect::<std::collections::HashSet<_>>();

    let mut broken: serde_json::Value =
        serde_saphyr::from_str(&fs::read_to_string(&lockfile_path).expect("read lockfile"))
            .expect("parse lockfile as value");
    for metadata in broken["packages"]
        .as_object_mut()
        .expect("packages")
        .values_mut()
    {
        metadata
            .as_object_mut()
            .expect("package metadata")
            .remove("resolution");
        metadata["deprecated"] = serde_json::json!("stale metadata");
    }
    for snapshot in broken["snapshots"]
        .as_object_mut()
        .expect("snapshots")
        .values_mut()
    {
        snapshot["transitivePeerDependencies"] = serde_json::json!("broken metadata");
    }
    fs::write(&lockfile_path, serde_saphyr::to_string(&broken).expect("serialize broken lockfile"))
        .expect("write broken lockfile");

    let command = new_pacquet_command(&workspace).with_env("CI", "true");
    command
        .with_args(["install", "--fix-lockfile", "--lockfile-only"])
        .assert()
        .success();

    let repaired = pnpm_lockfile::Lockfile::load_from_path(&lockfile_path)
        .expect("load repaired lockfile")
        .expect("repaired lockfile");
    assert_eq!(
        repaired.packages
            .as_ref()
            .expect("repaired packages")
            .keys()
            .cloned()
            .collect::<std::collections::HashSet<_>>(),
        original_package_keys,
    );
    assert_eq!(
        repaired.snapshots
            .as_ref()
            .expect("repaired snapshots")
            .keys()
            .cloned()
            .collect::<std::collections::HashSet<_>>(),
        original_snapshot_keys,
    );
    assert!(
        repaired.packages
            .as_ref()
            .expect("repaired packages")
            .values()
            .all(|metadata| metadata.deprecated.as_deref() != Some("stale metadata")),
    );
    assert!(
        repaired.packages
            .as_ref()
            .expect("repaired packages")
            .values()
            .all(|metadata| metadata.resolution.checkable_integrity().is_some()),
    );
    assert!(
        repaired.snapshots
            .as_ref()
            .expect("repaired snapshots")
            .values()
            .all(|snapshot| snapshot.transitive_peer_dependencies.is_none()),
    );

    drop((root, mock_instance));
}

#[test]
fn filtered_fix_lockfile_preserves_unselected_snapshot_metadata() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write workspace manifest");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root manifest");
    let selected = workspace.join("packages/selected");
    let unselected = workspace.join("packages/unselected");
    fs::create_dir_all(&selected).expect("create selected project");
    fs::create_dir_all(&unselected).expect("create unselected project");
    fs::write(
        selected.join("package.json"),
        serde_json::json!({
            "name": "selected",
            "version": "1.0.0",
            "dependencies": { "is-positive": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write selected manifest");
    fs::write(
        unselected.join("package.json"),
        serde_json::json!({
            "name": "unselected",
            "version": "1.0.0",
            "optionalDependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write unselected manifest");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let original = pnpm_lockfile::Lockfile::load_from_path(&lockfile_path)
        .expect("load original lockfile")
        .expect("original lockfile");
    let optional_snapshot_keys: std::collections::HashSet<_> = original
        .snapshots
        .as_ref()
        .expect("original snapshots")
        .iter()
        .filter(|(_, snapshot)| snapshot.optional)
        .map(|(key, _)| key.clone())
        .collect();
    assert!(!optional_snapshot_keys.is_empty());

    let mut broken: serde_json::Value = serde_saphyr::from_str(
        &fs::read_to_string(&lockfile_path).expect("read original lockfile"),
    )
    .expect("parse original lockfile as YAML value");
    broken["settings"] = serde_json::json!("invalid");
    fs::write(&lockfile_path, serde_saphyr::to_string(&broken).expect("serialize broken lockfile"))
        .expect("write broken lockfile");

    new_pacquet_command(&workspace)
        .with_args(["--filter", "selected", "install", "--fix-lockfile", "--lockfile-only"])
        .assert()
        .success();

    let repaired = pnpm_lockfile::Lockfile::load_from_path(&lockfile_path)
        .expect("load repaired lockfile")
        .expect("repaired lockfile");
    let repaired_snapshots = repaired.snapshots.as_ref().expect("repaired snapshots");
    assert!(
        optional_snapshot_keys
            .iter()
            .all(|key| { repaired_snapshots.get(key).is_some_and(|snapshot| snapshot.optional) }),
    );

    drop((root, mock_instance));
}

#[test]
fn filtered_fix_lockfile_accepts_a_local_override_from_a_workspace_catalog() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\ncatalog:\n  '@pnpm.e2e/dep-of-pkg-with-1-dep': file:./vendor/helper\noverrides:\n  '@pnpm.e2e/pkg-with-1-dep>@pnpm.e2e/dep-of-pkg-with-1-dep': 'catalog:'\n",
    )
    .expect("write workspace manifest");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "name": "root", "private": true }).to_string(),
    )
    .expect("write root manifest");
    let helper = workspace.join("vendor/helper");
    fs::create_dir_all(&helper).expect("create helper");
    fs::write(
        helper.join("package.json"),
        serde_json::json!({ "name": "@pnpm.e2e/dep-of-pkg-with-1-dep", "version": "100.0.0" })
            .to_string(),
    )
    .expect("write helper manifest");
    let selected = workspace.join("packages/selected");
    fs::create_dir_all(&selected).expect("create selected project");
    fs::write(
        selected.join("package.json"),
        serde_json::json!({
            "name": "selected",
            "version": "1.0.0",
            "dependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write selected manifest");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    assert!(
        fs::read_to_string(&lockfile_path).expect("read lockfile").contains("vendor/helper"),
        "the override must resolve to the local helper",
    );

    new_pacquet_command(&workspace)
        .with_args(["--filter", "selected", "install", "--fix-lockfile", "--lockfile-only"])
        .assert()
        .success();

    drop((root, mock_instance));
}

fn locked_package<'a>(
    lockfile: &'a pnpm_lockfile::Lockfile,
    package_key: &str,
) -> &'a pnpm_lockfile::PackageMetadata {
    lockfile.packages
        .as_ref()
        .expect("packages")
        .get(&package_key.parse().expect("parse package key"))
        .unwrap_or_else(|| panic!("missing package {package_key}"))
}

/// Record a deprecation notice the registry metadata does not carry, so only
/// the lockfile can supply it.
fn record_lockfile_only_deprecation(lockfile_path: &std::path::Path, package_key: &str) {
    let mut lockfile = pnpm_lockfile::Lockfile::load_from_path(lockfile_path)
        .expect("load lockfile")
        .expect("lockfile present");
    let metadata = lockfile.packages
        .as_mut()
        .expect("packages")
        .get_mut(&package_key.parse().expect("parse package key"))
        .unwrap_or_else(|| panic!("missing package {package_key}"));
    metadata.deprecated = Some("locked deprecation".to_string());
    lockfile
        .save_to_path(lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("write lockfile");
}

#[test]
fn fix_lockfile_preserves_has_bin_and_deprecated() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info: AddMockedRegistry { mock_instance, .. },
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let pkg_json = serde_json::json!({
        "dependencies": {
            "is-positive": "1.0.0",
            "@pnpm.e2e/hello-world-js-bin": "1.0.0",
        },
    });
    fs::write(workspace.join("package.json"), pkg_json.to_string()).expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    record_lockfile_only_deprecation(&lockfile_path, "is-positive@1.0.0");

    new_pacquet_command(&workspace)
        .with_args(["install", "--fix-lockfile", "--lockfile-only"])
        .assert()
        .success();

    let repaired = pnpm_lockfile::Lockfile::load_from_path(&lockfile_path)
        .expect("load repaired lockfile")
        .expect("repaired lockfile");
    assert_eq!(
        locked_package(&repaired, "is-positive@1.0.0").deprecated.as_deref(),
        Some("locked deprecation"),
    );
    assert_eq!(locked_package(&repaired, "@pnpm.e2e/hello-world-js-bin@1.0.0").has_bin, Some(true));

    drop((root, mock_instance));
}

#[test]
fn frozen_isolated_install_rejects_required_incompatible_engine_in_strict_mode() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_required_incompatible_engine_fixture(&workspace, false);
    pacquet
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    let strict_workspace_yaml = workspace_yaml.replace("engineStrict: false", "engineStrict: true");
    assert_ne!(
        strict_workspace_yaml, workspace_yaml,
        "fixture must contain the non-strict setting before the frozen install",
    );
    fs::write(&workspace_yaml_path, strict_workspace_yaml).expect("write pnpm-workspace.yaml");

    let assert = new_pacquet_command(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    eprintln!("STDERR:\n{stderr}\n");
    assert!(
        stderr.contains("Unsupported engine for incompatible-engine@file:incompatible-engine"),
        "stderr must identify the incompatible lockfile package ID; got:\n{stderr}",
    );
    assert!(
        stderr.contains(r#"wanted: {"node":">=999.0.0"}"#),
        "stderr must report the required Node.js version; got:\n{stderr}",
    );

    drop((root, mock_instance));
}

#[test]
fn frozen_install_honors_the_store_dir_cli_option() {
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
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
        },
    });
    fs::write(&manifest_path, package_json_content.to_string()).expect("write to package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    std::process::Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["install", "--frozen-lockfile", "--store-dir=frozen-store"])
        .assert()
        .success();

    let frozen_store = workspace.join("frozen-store").join(STORE_VERSION);
    eprintln!("Frozen install must populate the CLI-selected store: {frozen_store:?}");
    assert!(frozen_store.join("index.db").is_file());

    drop((root, mock_instance));
}

// Ignored on CI: the test drives the registry fixture with hundreds of
// concurrent tarball fetches and reliably reports ConnectionAborted (Windows) /
// ConnectionReset (macOS) / ConnectionClosed (Ubuntu) on hosted runners. Run
// manually with `cargo test --test install -- --ignored
// frozen_lockfile_should_be_able_to_handle_big_lockfile`.
#[ignore = "flaky on CI: registry fixture drops connections under concurrent load"]
#[test]
fn frozen_lockfile_should_be_able_to_handle_big_lockfile() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    eprintln!("Creating package.json...");
    let manifest_path = workspace.join("package.json");
    fs::write(manifest_path, BIG_MANIFEST).expect("write to package.json");

    eprintln!("Creating pnpm-lock.yaml...");
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    fs::write(lockfile_path, BIG_LOCKFILE).expect("write to pnpm-lock.yaml");

    eprintln!("Patching .npmrc...");
    let npmrc_path = workspace.join(".npmrc");
    OpenOptions::new()
        .append(true)
        .open(npmrc_path)
        .expect("open .npmrc to append")
        .write_all(b"\nlockfile=true\n")
        .expect("append to .npmrc");

    eprintln!("Executing command...");
    pacquet
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    drop((root, mock_instance));
}

/// End-to-end coverage for the `cache+node_modules` shortcut. After a
/// successful install, deleting `pnpm-lock.yaml` but keeping `node_modules`
/// (and the materialized `node_modules/.pnpm/lock.yaml`) should let the
/// next `pnpm install` skip resolution and regenerate the lockfile
/// from the on-disk snapshot.
#[test]
fn install_regenerates_lockfile_from_node_modules_when_wanted_is_missing() {
    use std::process::Command;
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    eprintln!("Creating package.json...");
    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
        },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write to package.json");

    eprintln!("Priming with the first install...");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    assert!(lockfile_path.exists(), "first install must produce pnpm-lock.yaml");

    eprintln!("Removing pnpm-lock.yaml; node_modules/.pnpm/lock.yaml stays intact...");
    fs::remove_file(&lockfile_path).expect("remove pnpm-lock.yaml");
    // The test helper writes a `pnpm-workspace.yaml` for storeDir/cacheDir
    // config, which makes `optimistic_repeat_install` treat this as a
    // workspace install and skip the missing-wanted-lockfile invalidator.
    // Drop the workspace state file so the freshness fast path falls
    // through to the regular install dispatch where the synthesis logic
    // lives. Real-world single-project installs (no pnpm-workspace.yaml)
    // hit the `wanted lockfile missing` gate at
    // `optimistic_repeat_install.rs:149` directly.
    fs::remove_file(workspace.join("node_modules/.pnpm-workspace-state-v1.json"))
        .expect("remove .pnpm-workspace-state-v1.json");

    eprintln!("Re-running install with --reporter=ndjson...");
    let pacquet_rerun =
        Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(&workspace);
    let output = pacquet_rerun
        .with_args(["--reporter=ndjson", "install"])
        .output()
        .expect("run pacquet install");
    assert!(
        output.status.success(),
        "second install must succeed: stderr={}",
        String::from_utf8_lossy(&output.stderr),
    );

    let stderr = String::from_utf8(output.stderr).expect("stderr is utf-8");
    let up_to_date = stderr
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .filter_map(Result::ok)
        .find(|record| {
            record.get("name").and_then(|v| v.as_str()) == Some("pnpm")
                && record.get("level").and_then(|v| v.as_str()) == Some("info")
                && record.get("message").and_then(|v| v.as_str())
                    == Some("Lockfile is up to date, resolution step is skipped")
        });
    assert!(
        up_to_date.is_some(),
        "expected `name: \"pnpm\" / level: \"info\"` up-to-date log in NDJSON stderr; got:\n{stderr}",
    );

    let regenerated = fs::read_to_string(&lockfile_path).expect("pnpm-lock.yaml was regenerated");
    assert!(
        regenerated.contains("@pnpm.e2e/hello-world-js-bin-parent")
            && regenerated.contains("@pnpm.e2e/hello-world-js-bin"),
        "regenerated pnpm-lock.yaml must list the installed packages:\n{regenerated}",
    );

    drop((root, mock_instance));
}

/// End-to-end coverage for the no-op short-circuit. After a successful
/// install, a second `pnpm install --frozen-lockfile` against an
/// untouched workspace must skip materialization and emit pnpm's
/// `name: "pnpm" / level: "info"` "Lockfile is up to date, resolution
/// step is skipped" log.
#[test]
fn frozen_install_short_circuits_when_node_modules_is_up_to_date() {
    use std::process::Command;
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    eprintln!("Creating package.json...");
    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
        },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write to package.json");

    eprintln!("Priming with the first install...");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    eprintln!("Re-running with --frozen-lockfile + --reporter=ndjson...");
    let pacquet_rerun =
        Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(&workspace);
    let output = pacquet_rerun
        .with_args(["--reporter=ndjson", "install", "--frozen-lockfile"])
        .output()
        .expect("run pacquet install --frozen-lockfile");
    assert!(
        output.status.success(),
        "second install must succeed: stderr={}",
        String::from_utf8_lossy(&output.stderr),
    );

    let stderr = String::from_utf8(output.stderr).expect("stderr is utf-8");
    let up_to_date = stderr
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .filter_map(Result::ok)
        .find(|record| {
            record.get("name").and_then(|v| v.as_str()) == Some("pnpm")
                && record.get("level").and_then(|v| v.as_str()) == Some("info")
                && record.get("message").and_then(|v| v.as_str())
                    == Some("Lockfile is up to date, resolution step is skipped")
        });
    assert!(
        up_to_date.is_some(),
        "expected `name: \"pnpm\" / level: \"info\"` up-to-date log in NDJSON stderr; got:\n{stderr}",
    );

    drop((root, mock_instance));
}

/// The reason `--frozen-store` exists: install against a package store that
/// lives on a read-only filesystem (a Nix store, a read-only bind mount, an
/// OCI layer). A complete store plus an up-to-date lockfile is all a
/// `--frozen-lockfile` install needs, yet the install would still fail
/// because opening the WAL-mode `index.db` tries to create `-wal`/`-shm`
/// sidecars in the store directory. This test enables the global virtual store
/// so its marker setup is covered too. `--frozen-store` opens the index through
/// the `immutable=1` URI ([`StoreIndex::open_immutable`]) and replaces the
/// store-index writer with a drain-and-drop stub
/// ([`StoreIndexWriter::spawn_disabled`]), so the install reads from the
/// store and materializes `node_modules` without creating a single file under
/// the (here `0555`) store root.
///
/// This is the Rust parallel to the TypeScript end-to-end coverage that
/// caught the equivalent worker-thread regression in pnpm
/// (`@pnpm/worker` opened its own *writable* `StoreIndex` on every cache hit).
/// pacquet has no analogous bug, frozen-store reads go through the immutable
/// [`StoreIndex::shared_immutable_in`] and every warm-path store write is
/// either gated under `frozenStore` or best-effort, so there is no clean
/// hard-fail negative control here; the load-bearing assertion is that the
/// install *succeeds* against a genuinely read-only store and mutates nothing.
#[cfg(unix)]
#[test]
fn frozen_store_installs_against_a_read_only_global_virtual_store() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;

    enable_gvs_in_workspace_yaml(&workspace, "");

    eprintln!("Creating package.json...");
    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
        },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write to package.json");

    eprintln!("Priming the store and lockfile with a writable install...");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    // Drop node_modules so the frozen run cannot take the up-to-date
    // short-circuit; it must re-materialize from the store, which
    // exercises the read path against the now read-only index.
    eprintln!("Removing node_modules so the frozen install re-materializes...");
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    eprintln!("Making every directory in the store tree read-only (0555)...");
    set_dir_modes(&store_dir, 0o555);

    // The store root is `<store-dir>/v11` (the `STORE_VERSION` suffix), which
    // is where `index.db` and the CAFS shards live.
    let store_root = store_dir.join("v11");
    assert!(store_root.join("links").is_dir(), "the priming install must populate the GVS");

    // Guard: prove the chmod actually took. A green result below would be a
    // false pass if the store dir were somehow still writable.
    assert!(
        fs::write(store_root.join("pacquet-write-probe"), b"x").is_err(),
        "the store root must be read-only for this test to mean anything",
    );

    eprintln!("Running install --frozen-lockfile --frozen-store --offline...");
    let output = new_pacquet_command(&workspace)
        .with_args(["install", "--frozen-lockfile", "--frozen-store", "--offline"])
        .output()
        .expect("run pacquet install --frozen-store");
    assert!(
        output.status.success(),
        "frozen-store install against a read-only store must succeed: stderr={}",
        String::from_utf8_lossy(&output.stderr),
    );

    eprintln!("node_modules must be materialized from the read-only store...");
    let symlink_path = workspace.join("node_modules/@pnpm.e2e/hello-world-js-bin-parent");
    assert!(
        is_symlink_or_junction(&symlink_path).expect("stat the dependency symlink"),
        "the direct dependency must be linked into node_modules",
    );
    let package_dir = fs::canonicalize(&symlink_path).expect("resolve the dependency symlink");
    let canonical_gvs_root =
        fs::canonicalize(store_root.join("links")).expect("resolve the GVS root");
    assert!(
        package_dir.starts_with(&canonical_gvs_root),
        "the dependency must be linked from the read-only GVS: {package_dir:?}",
    );

    eprintln!("No WAL/SHM/journal sidecars may have been created under the store...");
    for sidecar in ["index.db-wal", "index.db-shm", "index.db-journal"] {
        assert!(
            !store_root.join(sidecar).exists(),
            "frozen-store must not create the {sidecar} sidecar under the read-only store",
        );
    }

    // Restore writability so the TempDir can clean itself up, unlinking a
    // file needs write permission on its *parent* directory.
    set_dir_modes(&store_dir, 0o755);

    drop((root, mock_instance));
}

/// `--frozen-store` with a configured `pnprServer` is a hard config conflict:
/// the pnpr path resolves and streams missing files straight into the store,
/// which `frozenStore` opens read-only. pacquet must refuse up front with
/// `ERR_PNPM_FROZEN_STORE_INCOMPATIBLE_WITH_PNPR` (before any network), matching
/// pnpm's guard in `installFromPnpmRegistry`. The server URL points at a closed
/// port precisely to prove the guard fires before any connection is attempted.
#[test]
fn frozen_store_with_a_pnpr_server_is_a_config_conflict() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let manifest_path = workspace.join("package.json");
    let package_json = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/hello-world-js-bin-parent": "1.0.0",
        },
    });
    fs::write(&manifest_path, package_json.to_string()).expect("write to package.json");

    let output = pacquet
        .with_args(["install", "--frozen-store", "--pnpr-server", "http://127.0.0.1:0"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&output.get_output().stderr);
    eprintln!("stderr={stderr}");
    let flattened = flatten_report(&stderr);
    assert!(
        flattened.contains("ERR_PNPM_FROZEN_STORE_INCOMPATIBLE_WITH_PNPR"),
        "stderr did not carry the frozen-store/pnpr conflict code: {stderr}",
    );

    drop((root, mock_instance));
}

#[test]
fn frozen_lockfile_setting_drives_the_headless_install() {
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
    workspace_yaml.push_str("frozenLockfile: true\n");
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": { "@pnpm.e2e/hello-world-js-bin": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");

    let assert = new_pacquet_command(&workspace)
        .with_arg("install")
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    eprintln!("STDERR:\n{stderr}\n");
    assert!(
        stderr.contains("Headless installation requires a pnpm-lock.yaml file"),
        "the setting alone must take the frozen path; got:\n{stderr}",
    );

    pacquet
        .with_args(["install", "--no-frozen-lockfile"])
        .assert()
        .success();
    assert!(workspace.join("pnpm-lock.yaml").is_file(), "--no-frozen-lockfile must overrule");

    drop((root, mock_instance));
}

/// The current lockfile in `node_modules` must not stand in for a missing
/// `pnpm-lock.yaml` under `--frozen-lockfile`, or a second run would pass
/// (<https://github.com/pnpm/pnpm/issues/19315>).
#[test]
fn frozen_install_never_restores_a_missing_lockfile() {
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
            "dependencies": { "@pnpm.e2e/hello-world-js-bin": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    fs::remove_file(&lockfile_path).expect("remove pnpm-lock.yaml");

    for attempt in ["first", "second"] {
        let assert = new_pacquet_command(&workspace)
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
        eprintln!("STDERR of the {attempt} run:\n{stderr}\n");
        assert!(stderr.contains("ERR_PNPM_NO_LOCKFILE"));
        assert!(!lockfile_path.exists(), "the {attempt} run wrote pnpm-lock.yaml");
    }

    new_pacquet_command(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(lockfile_path.is_file(), "an install that is not frozen must restore pnpm-lock.yaml");

    drop((root, mock_instance));
}

/// `add`, `remove` and `update` pass their install the loader rather
/// than the document it loaded, so the install reports the merge from
/// its own load the way a plain install does.
#[test]
fn add_over_a_conflicted_lockfile_reports_the_merge() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_conflicted_lockfile_fixture(&workspace);

    let output = new_pacquet_command(&workspace)
        .with_args(["add", "@pnpm.e2e/foo@100.0.0", "--lockfile-only"])
        .assert()
        .success();

    assert_merged_conflicted_lockfile(
        &workspace,
        &String::from_utf8_lossy(&output.get_output().stdout),
    );

    drop((root, mock_instance));
}

/// The merge is reported by the install that performs it, not by the
/// command's own load, so a run that returns before installing anything
/// leaves the file conflicted without claiming to have merged it.
#[test]
fn a_command_that_installs_nothing_claims_no_merge() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_conflicted_lockfile_fixture(&workspace);
    let conflicted = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");

    let output = new_pacquet_command(&workspace)
        .with_args(["remove", "@pnpm.e2e/not-a-dependency", "--lockfile-only"])
        .assert();
    let stdout = String::from_utf8_lossy(&output.get_output().stdout);
    eprintln!("STDOUT:\n{stdout}");

    assert!(
        !stdout.contains("Merge conflict detected"),
        "nothing was installed, so nothing merged",
    );
    assert_eq!(
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile"),
        conflicted,
        "the lockfile is left exactly as it was found",
    );

    drop((root, mock_instance));
}

/// pnpm/pnpm#14912: `pnpm-lock.yaml` describes the manifest, not the
/// `--prod` / `--dev` filter the run was invoked with, so a filtered
/// install records every dependency group and a later unfiltered frozen
/// install accepts what it wrote. The filter reaches the virtual store
/// instead.
fn assert_group_filter_reaches_materialization_only(
    filter: &str,
    excluded: (&str, &str),
    expected_added: u64,
) {
    const PROD: (&str, &str) = ("@pnpm.e2e/pkg-with-1-dep", "100.0.0");
    const DEV: (&str, &str) = ("@pnpm.e2e/hello-world-js-bin", "1.0.0");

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
            "dependencies": { PROD.0: PROD.1 },
            "devDependencies": { DEV.0: DEV.1 },
            "optionalDependencies": { "@pnpm.e2e/qar": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");

    let install = pacquet
        .with_args(["install", filter, "--reporter=ndjson"])
        .assert()
        .success();

    let wanted = super::read_lockfile(&workspace.join("pnpm-lock.yaml"));
    dbg!(&wanted);
    for (group, dependency) in [
        ("dependencies", PROD.0),
        ("devDependencies", DEV.0),
        ("optionalDependencies", "@pnpm.e2e/qar"),
    ] {
        assert!(
            super::importer_has_group_dependency(
                &wanted,
                pnpm_lockfile::Lockfile::ROOT_IMPORTER_KEY,
                group,
                dependency,
            ),
            "`install {filter}` dropped {group} from the wanted lockfile",
        );
    }

    let slot = |(name, version): (&str, &str)| {
        workspace
            .join("node_modules/.pnpm")
            .join(format!("{}@{version}", name.replace('/', "+")))
    };
    let installed = if excluded == DEV { PROD } else { DEV };
    assert!(slot(installed).is_dir(), "`install {filter}` must materialize the group it installs");
    assert!(
        !slot(excluded).exists(),
        "`install {filter}` must not materialize the group it excludes",
    );
    // The slot assertions above only see the end state. This is the
    // count the pipeline decided to import, which pnpm renders as
    // `Packages: +N`, so a group that materializes and is cleaned up
    // again still fails here.
    let added: Vec<u64> = super::ndjson_records(install.get_output())
        .iter()
        .filter_map(|record| {
            (record["name"] == "pnpm:stats")
                .then(|| record["added"].as_u64())
                .flatten()
        })
        .collect();
    assert_eq!(added, vec![expected_added], "`install {filter}` imported the wrong package count");

    new_pacquet_command(&workspace)
        .with_args(["install", "--frozen-lockfile", "--lockfile-only"])
        .assert()
        .success();

    drop((root, mock_instance));
}

#[test]
fn a_prod_install_records_every_group_and_materializes_only_production() {
    // `@pnpm.e2e/pkg-with-1-dep` plus its dependency, plus the optional
    // `@pnpm.e2e/qar` a bare `--prod` keeps.
    assert_group_filter_reaches_materialization_only(
        "--prod",
        ("@pnpm.e2e/hello-world-js-bin", "1.0.0"),
        3,
    );
}

#[test]
fn a_dev_install_records_every_group_and_materializes_only_development() {
    // `@pnpm.e2e/hello-world-js-bin` alone: a dev-only install drops the
    // project's optional dependencies along with the production ones.
    assert_group_filter_reaches_materialization_only(
        "--dev",
        ("@pnpm.e2e/pkg-with-1-dep", "100.0.0"),
        1,
    );
}

/// Commands that run before the first install record the env document
/// alone. A frozen install of a project with no dependencies accepts it,
/// even with the trailing separator trimmed off, and keeps it in front of
/// the main document it writes (<https://github.com/pnpm/pnpm/issues/16477>).
#[test]
fn frozen_install_accepts_a_lockfile_with_only_the_env_document() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"name":"app","dependencies":{}}"#)
        .expect("write package.json");
    let env_document = "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    configDependencies: {}\n\npackages: {}\n\nsnapshots: {}\n";
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    fs::write(&lockfile_path, format!("---\n{env_document}")).expect("write pnpm-lock.yaml");

    pacquet
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    let lockfile = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    eprintln!("pnpm-lock.yaml:\n{lockfile}");
    assert!(
        lockfile.starts_with(&format!("---\n{env_document}---\n")),
        "the env document must lead the lockfile",
    );
    drop((root, mock_instance));
}

/// Stage `pnpm-lock.yaml` as a relative symlink to a lockfile outside the
/// project, then add a local dependency so the next install must change it.
/// Returns the symlink's target.
#[cfg(unix)]
fn stage_symlinked_lockfile_needing_update(
    pacquet: std::process::Command,
    root: &std::path::Path,
    workspace: &std::path::Path,
) -> std::path::PathBuf {
    fs::write(workspace.join("package.json"), r#"{"name":"app","version":"1.0.0"}"#).unwrap();
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let source = root.join("source");
    fs::create_dir(&source).unwrap();
    let source_lockfile = source.join("pnpm-lock.yaml");
    fs::rename(workspace.join("pnpm-lock.yaml"), &source_lockfile).unwrap();
    std::os::unix::fs::symlink("../source/pnpm-lock.yaml", workspace.join("pnpm-lock.yaml"))
        .unwrap();
    fs::create_dir(workspace.join("dep")).unwrap();
    fs::write(workspace.join("dep/package.json"), r#"{"name":"dep","version":"1.0.0"}"#).unwrap();
    fs::write(
        workspace.join("package.json"),
        r#"{"name":"app","version":"1.0.0","dependencies":{"dep":"file:./dep"}}"#,
    )
    .unwrap();
    source_lockfile
}

/// <https://github.com/pnpm/pnpm/issues/17222>
#[cfg(unix)]
#[test]
fn symlinked_lockfile_writes_through_into_a_target_dir() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let source_lockfile = stage_symlinked_lockfile_needing_update(pacquet, root.path(), &workspace);

    new_pacquet_command(&workspace)
        .with_env("PNPM_CONFIG_SYMLINKED_LOCKFILE_TARGET_DIRS", target_dirs_json(&source_lockfile))
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    assert!(fs::symlink_metadata(workspace.join("pnpm-lock.yaml")).unwrap().is_symlink());
    let lockfile = fs::read_to_string(&source_lockfile).unwrap();
    eprintln!("LOCKFILE:\n{lockfile}");
    assert!(lockfile.contains("file:dep"), "the symlink target must receive the update");

    drop((root, mock_instance));
}

/// The repository that commits the symlink must not be the one that allows
/// writing through it.
#[cfg(unix)]
#[test]
fn changed_symlinked_lockfile_is_refused_even_if_the_workspace_yaml_allows_it() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let workspace_yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
    let source_lockfile = stage_symlinked_lockfile_needing_update(pacquet, root.path(), &workspace);
    let allowed_dirs = target_dirs_json(&source_lockfile);
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("{workspace_yaml}\nsymlinkedLockfileTargetDirs: {allowed_dirs}\n"),
    )
    .unwrap();
    let before = fs::read_to_string(&source_lockfile).unwrap();

    let output = new_pacquet_command(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .failure();

    let stderr = String::from_utf8_lossy(&output.get_output().stderr);
    eprintln!("STDERR:\n{stderr}");
    assert!(stderr.contains("Refusing to write symlinked lockfile"));
    assert!(fs::symlink_metadata(workspace.join("pnpm-lock.yaml")).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&source_lockfile).unwrap(), before);

    drop((root, mock_instance));
}

/// A target outside every listed directory is refused like an unlisted link.
#[cfg(unix)]
#[test]
fn symlinked_lockfile_outside_the_allowed_dirs_is_refused() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let source_lockfile = stage_symlinked_lockfile_needing_update(pacquet, root.path(), &workspace);
    let before = fs::read_to_string(&source_lockfile).unwrap();

    let output = new_pacquet_command(&workspace)
        .with_env(
            "PNPM_CONFIG_SYMLINKED_LOCKFILE_TARGET_DIRS",
            target_dirs_json(&workspace.join("pnpm-lock.yaml")),
        )
        .with_args(["install", "--lockfile-only"])
        .assert()
        .failure();

    let stderr = String::from_utf8_lossy(&output.get_output().stderr);
    eprintln!("STDERR:\n{stderr}");
    assert!(stderr.contains("Refusing to write symlinked lockfile"));
    assert_eq!(fs::read_to_string(&source_lockfile).unwrap(), before);

    drop((root, mock_instance));
}

/// `symlinkedLockfileTargetDirs` listing the directory of `file`, as JSON.
#[cfg(unix)]
fn target_dirs_json(file: &std::path::Path) -> String {
    serde_json::to_string(&[file.parent().unwrap()]).unwrap()
}
