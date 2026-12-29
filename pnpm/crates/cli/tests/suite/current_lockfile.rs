//! Tests for writing and updating the current lockfile
//! (`node_modules/.pnpm/lock.yaml`), the record of what the last install
//! actually materialized, as opposed to `pnpm-lock.yaml`'s record of
//! what it resolved.

pub use _utils::*;

use crate::_utils;

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use std::{
    fs,
    path::Path,
    process::Command,
};

const CURRENT_LOCKFILE: &str = "node_modules/.pnpm/lock.yaml";

fn rerun(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(workspace)
}

fn package_names(lockfile: &pnpm_lockfile::Lockfile) -> Vec<String> {
    let mut names: Vec<String> = lockfile.packages
        .iter()
        .flat_map(|packages| packages.keys())
        .map(ToString::to_string)
        .collect();
    names.sort();
    names
}

fn assert_skipped_optional_is_retained(lockfile: &pnpm_lockfile::Lockfile) {
    dbg!(lockfile);
    assert!(
        importer_has_group_dependency(
            lockfile,
            pnpm_lockfile::Lockfile::ROOT_IMPORTER_KEY,
            "optionalDependencies",
            "@pnpm.e2e/not-compatible-with-any-os",
        ),
        "the root importer must retain the platform-skipped optional dependency",
    );
    assert!(
        has_snapshot(lockfile, "@pnpm.e2e/not-compatible-with-any-os", "1.0.0"),
        "the platform-skipped optional dependency must retain its snapshot",
    );
}

/// The current-lockfile half.
#[test]
fn a_frozen_install_writes_the_current_lockfile() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let package_json = serde_json::json!({
        "dependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    assert!(
        !workspace.join(CURRENT_LOCKFILE).exists(),
        "--lockfile-only materializes nothing, so there is nothing to record",
    );

    rerun(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    assert_eq!(
        package_names(&read_current_lockfile(&workspace)),
        ["@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0", "@pnpm.e2e/pkg-with-1-dep@100.0.0"],
    );

    drop((root, mock_instance));
}

/// The current
/// lockfile is a record of completed work, so a failed build must leave
/// none behind.
#[test]
fn a_failed_build_writes_no_current_lockfile() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let package_json = serde_json::json!({
        "dependencies": { "@pnpm.e2e/failing-postinstall": "1.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "allowBuilds:\n  '@pnpm.e2e/failing-postinstall': true\n",
    )
    .expect("write pnpm-workspace.yaml");

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let output = rerun(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .expect("run the frozen install");
    eprintln!(
        "frozen install output:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(!output.status.success(), "a failing postinstall must fail the install");

    assert!(
        !workspace.join(CURRENT_LOCKFILE).exists(),
        "a failed build must not leave a current lockfile claiming the install finished",
    );

    drop((root, mock_instance));
}

/// An install that stops after relinking a direct dependency leaves the
/// records of the previous install behind. Returning to that install's
/// lockfile must relink the dependency, not report the tree up to date.
#[test]
fn an_install_after_an_interrupted_one_relinks_what_it_changed() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let write_dependencies = |dependencies: serde_json::Value| {
        let manifest = serde_json::json!({ "dependencies": dependencies });
        fs::write(workspace.join("package.json"), manifest.to_string())
            .expect("write package.json");
    };
    let installed_version = || {
        let manifest = fs::read_to_string(workspace.join("node_modules/is-positive/package.json"))
            .expect("read the installed is-positive manifest");
        serde_json::from_str::<serde_json::Value>(&manifest).expect("parse the manifest")["version"]
            .clone()
    };
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "allowBuilds:\n  '@pnpm.e2e/failing-postinstall': true\n",
    )
    .expect("write pnpm-workspace.yaml");

    write_dependencies(serde_json::json!({ "is-positive": "1.0.0" }));
    pacquet
        .with_args(["install"])
        .assert()
        .success();
    let first_lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");

    // The failing build stops the install after it relinked `is-positive`.
    write_dependencies(serde_json::json!({
        "is-positive": "3.1.0",
        "@pnpm.e2e/failing-postinstall": "1.0.0",
    }));
    let output = rerun(&workspace)
        .with_arg("install")
        .output()
        .expect("run the interrupted install");
    assert!(!output.status.success(), "a failing postinstall must fail the install: {output:?}");
    assert_eq!(installed_version(), "3.1.0");

    write_dependencies(serde_json::json!({ "is-positive": "1.0.0" }));
    fs::write(workspace.join("pnpm-lock.yaml"), first_lockfile).expect("restore pnpm-lock.yaml");
    rerun(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_eq!(installed_version(), "1.0.0");

    drop((root, mock_instance));
}

/// Deleting
/// `pnpm-lock.yaml` must not re-resolve from scratch, the current
/// lockfile stands in, so the already-installed versions are preserved
/// and the wanted lockfile is regenerated from them.
#[test]
fn a_deleted_wanted_lockfile_is_regenerated_from_the_current_one() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let package_json = serde_json::json!({
        "dependencies": {
            "@pnpm.e2e/pkg-with-1-dep": "^100.0.0",
            "@pnpm.e2e/foo": "^100.0.0",
        },
        "optionalDependencies": {
            "@pnpm.e2e/not-compatible-with-any-os": "*",
        },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let wanted_path = workspace.join("pnpm-lock.yaml");
    let wanted = fs::read_to_string(&wanted_path).expect("read pnpm-lock.yaml");

    rerun(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    let current = read_current_lockfile(&workspace);
    let wanted_lockfile =
        serde_saphyr::from_str(&wanted).expect("parse the original pnpm-lock.yaml");
    assert_skipped_optional_is_retained(&wanted_lockfile);
    assert_skipped_optional_is_retained(&current);
    dbg!(&current, &wanted_lockfile);
    assert_eq!(
        current, wanted_lockfile,
        "the current lockfile must retain the platform-skipped optional dependency",
    );

    fs::remove_file(&wanted_path).expect("remove pnpm-lock.yaml");
    // The harness writes a `pnpm-workspace.yaml` for storeDir/cacheDir, so
    // without this the freshness fast path treats the run as a workspace
    // install and never reaches the synthesis branch.
    fs::remove_file(workspace.join("node_modules/.pnpm-workspace-state-v1.json"))
        .expect("remove the workspace state file");

    rerun(&workspace)
        .with_args(["install", "--lockfile-only", "--prefer-frozen-lockfile"])
        .assert()
        .success();

    let regenerated =
        fs::read_to_string(&wanted_path).expect("read the regenerated pnpm-lock.yaml");
    eprintln!("original pnpm-lock.yaml:\n{wanted}\nregenerated pnpm-lock.yaml:\n{regenerated}");
    assert_eq!(
        regenerated, wanted,
        "the wanted lockfile must be rebuilt from the current one, not re-resolved",
    );
    let regenerated_lockfile =
        serde_saphyr::from_str(&regenerated).expect("parse the regenerated pnpm-lock.yaml");
    assert_skipped_optional_is_retained(&regenerated_lockfile);
    let regenerated_current = read_current_lockfile(&workspace);
    dbg!(&regenerated_current, &current);
    assert_eq!(regenerated_current, current);

    drop((root, mock_instance));
}

#[test]
fn a_broken_wanted_lockfile_is_ignored_and_regenerated() {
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
            "dependencies": { "@pnpm.e2e/dep-of-pkg-with-1-dep": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    append_workspace_yaml_key(&workspace, "optimisticRepeatInstall", false);

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    fs::write(&lockfile_path, format!("{lockfile}\nlockfileVersion: '9.0'\n"))
        .expect("duplicate a top-level key");

    let output = rerun(&workspace)
        .with_args(["--reporter=ndjson", "install"])
        .output()
        .expect("run install with the broken wanted lockfile");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.status.success(), "install must ignore the broken wanted lockfile:\n{combined}");
    let canonical_workspace = dunce::canonicalize(&workspace).expect("canonicalize workspace");
    assert!(
        combined
            .lines()
            .map(serde_json::from_str::<serde_json::Value>)
            .filter_map(Result::ok)
            .any(|event| {
                event["name"] == "pnpm"
                    && event["level"] == "warn"
                    && event["prefix"] == canonical_workspace.to_string_lossy().as_ref()
                    && event["message"]
                        .as_str()
                        .is_some_and(|message| message.starts_with("Ignoring broken lockfile at "))
            }),
        "expected pnpm warning for the ignored wanted lockfile; got:\n{combined}",
    );

    let lockfile = read_lockfile(&lockfile_path);
    assert!(
        importer_has_group_dependency(
            &lockfile,
            pnpm_lockfile::Lockfile::ROOT_IMPORTER_KEY,
            "dependencies",
            "@pnpm.e2e/dep-of-pkg-with-1-dep",
        ),
        "the regenerated lockfile must record the dependency again",
    );

    drop((root, mock_instance));
}

/// A
/// duplicated mapping key is a broken file, not a mergeable one, and a
/// frozen install must refuse it rather than silently take one branch.
#[test]
fn a_wanted_lockfile_with_duplicate_keys_fails_a_frozen_install() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let package_json = serde_json::json!({
        "dependencies": { "@pnpm.e2e/dep-of-pkg-with-1-dep": "100.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");

    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    fs::write(&lockfile_path, format!("{lockfile}\nlockfileVersion: '9.0'\n"))
        .expect("duplicate a top-level key");

    let output = rerun(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .output()
        .expect("run the frozen install");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    eprintln!("frozen install output:\n{combined}");
    assert!(!output.status.success(), "a duplicated mapping key must fail the install");
    assert!(
        combined.contains("ERR_PNPM_BROKEN_LOCKFILE"),
        "expected the broken-lockfile error code; got:\n{combined}",
    );

    drop((root, mock_instance));
}

/// The current
/// lockfile records what was materialized, so excluding a dependency
/// group drops it from `packages:` even though the wanted lockfile still
/// carries it. The dev-only variant (`:213`) is covered by
/// `headless_install_include_filtering_excludes_production_group` in
/// `optional_dependencies.rs`, which asserts on disk rather than on the
/// current lockfile, a dev-only importer reads as empty to
/// `Lockfile::is_empty`, so no file is written.
#[test]
fn the_current_lockfile_is_filtered_to_the_installed_groups() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let package_json = serde_json::json!({
        "dependencies": { "@pnpm.e2e/foo": "100.0.0" },
        "devDependencies": { "@pnpm.e2e/bar": "100.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(
        package_names(&read_current_lockfile(&workspace)),
        ["@pnpm.e2e/bar@100.0.0", "@pnpm.e2e/foo@100.0.0"],
    );

    rerun(&workspace)
        .with_args(["install", "--prod"])
        .assert()
        .success();
    assert_eq!(
        package_names(&read_current_lockfile(&workspace)),
        ["@pnpm.e2e/foo@100.0.0"],
        "a prod-only install must drop the dev dependency it did not materialize",
    );

    rerun(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(
        package_names(&read_current_lockfile(&workspace)),
        ["@pnpm.e2e/bar@100.0.0", "@pnpm.e2e/foo@100.0.0"],
        "restoring the dev group must bring its package back",
    );

    drop((root, mock_instance));
}

/// Restoring stale
/// state files must not convince the install that `node_modules` is
/// already correct, the tree is re-derived from the wanted lockfile.
#[test]
fn stale_state_files_do_not_stop_node_modules_from_being_repaired() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    yaml.push_str("packageImportMethod: copy\noptimisticRepeatInstall: false\n");
    fs::write(&yaml_path, yaml).expect("configure copy imports");

    let manifest_path = workspace.join("package.json");
    let installed_version = |workspace: &Path| -> String {
        let manifest = workspace.join("node_modules/@pnpm.e2e/dep-of-pkg-with-1-dep/package.json");
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(manifest).expect("read the dep manifest"))
                .expect("parse the dep manifest");
        value["version"]
            .as_str()
            .expect("version string")
            .to_string()
    };

    let pin = |version: &str| {
        let package_json = serde_json::json!({
            "dependencies": { "@pnpm.e2e/dep-of-pkg-with-1-dep": version },
        });
        fs::write(&manifest_path, package_json.to_string()).expect("write package.json");
    };

    pin("100.0.0");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(installed_version(&workspace), "100.0.0");

    let stale_modules = fs::read(workspace.join("node_modules/.modules.yaml")).expect("read state");
    let stale_current = fs::read(workspace.join(CURRENT_LOCKFILE)).expect("read state");

    pin("100.1.0");
    rerun(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(installed_version(&workspace), "100.1.0");

    // Roll both state files back to what the 100.0.0 install wrote while
    // node_modules holds 100.1.0, the shape an interrupted install or a
    // bad merge leaves behind.
    fs::write(workspace.join("node_modules/.modules.yaml"), &stale_modules).expect("restore state");
    fs::write(workspace.join(CURRENT_LOCKFILE), &stale_current).expect("restore state");

    pin("100.0.0");
    rerun(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(
        installed_version(&workspace),
        "100.0.0",
        "node_modules must be re-derived from the wanted lockfile, not trusted from stale state",
    );

    drop((root, mock_instance));
}

/// The
/// current-lockfile half: the record stays with the project even when
/// the packages it names live in the shared store.
#[test]
fn a_global_virtual_store_install_still_writes_the_current_lockfile() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let package_json = serde_json::json!({
        "dependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");
    enable_gvs_in_workspace_yaml(&workspace, "");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let expected = package_names(&read_current_lockfile(&workspace));
    assert_eq!(
        expected,
        ["@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0", "@pnpm.e2e/pkg-with-1-dep@100.0.0"],
    );

    fs::remove_dir_all(workspace.join("node_modules")).expect("wipe node_modules");
    rerun(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    assert_eq!(package_names(&read_current_lockfile(&workspace)), expected);

    drop((root, mock_instance));
}

/// The short-circuit gates on the two lockfiles being equal, so a
/// current lockfile that dropped the skipped optional would disable it
/// forever (<https://github.com/pnpm/pnpm/issues/13312>).
#[test]
fn a_skipped_optional_dependency_still_lets_a_repeat_frozen_install_be_a_no_op() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let package_json = serde_json::json!({
        "dependencies": { "@pnpm.e2e/pkg-with-1-dep": "100.0.0" },
        "optionalDependencies": { "@pnpm.e2e/not-compatible-with-any-os": "*" },
        "scripts": {
            "postinstall": r#"node -e "require('fs').appendFileSync('postinstall.log', 'x')""#,
        },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let wanted_text =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    let wanted: pnpm_lockfile::Lockfile =
        serde_saphyr::from_str(&wanted_text).expect("parse pnpm-lock.yaml");
    assert_eq!(
        read_current_lockfile(&workspace),
        wanted,
        "the skipped optional dependency must leave both lockfiles identical",
    );

    let log_path = workspace.join("postinstall.log");
    assert_eq!(fs::read_to_string(&log_path).expect("read postinstall.log"), "x");

    rerun(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(&log_path).expect("read postinstall.log"),
        "x",
        "the repeat frozen install must short-circuit instead of re-running the postinstall",
    );

    drop((root, mock_instance));
}

#[test]
fn a_broken_current_lockfile_is_ignored_with_a_warning() {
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
            "dependencies": { "@pnpm.e2e/dep-of-pkg-with-1-dep": "100.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    yaml.push_str("optimisticRepeatInstall: false\n");
    fs::write(&yaml_path, yaml).expect("disable the optimistic repeat-install shortcut");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let current_path = workspace.join(CURRENT_LOCKFILE);
    let current = fs::read_to_string(&current_path).expect("read current lockfile");
    fs::write(&current_path, format!("{current}\nlockfileVersion: '9.0'\n"))
        .expect("break current lockfile with a duplicate key");

    let output = rerun(&workspace)
        .with_args(["--reporter=ndjson", "install"])
        .output()
        .expect("run install with the broken current lockfile");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let canonical_workspace = dunce::canonicalize(&workspace).expect("canonicalize workspace");
    assert!(
        output.status.success(),
        "install must ignore the broken current lockfile:\n{combined}",
    );
    assert!(
        combined
            .lines()
            .map(serde_json::from_str::<serde_json::Value>)
            .filter_map(Result::ok)
            .any(|event| {
                event["name"] == "pnpm"
                    && event["level"] == "warn"
                    && event["prefix"] == canonical_workspace.to_string_lossy().as_ref()
                    && event["message"]
                        .as_str()
                        .is_some_and(|message| message.starts_with("Ignoring broken lockfile at "))
            },),
        "expected pnpm warning for the ignored current lockfile; got:\n{combined}",
    );
    let _ = read_current_lockfile(&workspace);

    drop((root, mock_instance));
}

/// The install that ran before the interrupted one.
#[derive(Debug, Clone, Copy)]
enum PriorInstall {
    None,
    Finished,
}

impl PriorInstall {
    fn run(self, workspace: &Path) {
        match self {
            PriorInstall::None => {}
            PriorInstall::Finished => {
                rerun(workspace)
                    .with_arg("install")
                    .assert()
                    .success();
            }
        }
    }
}

/// A project with `dependencies`, installed as `prior` says, then an install
/// that a failing dependency build stopped after it linked `is-positive`.
/// `package.json` is back to `dependencies` afterwards.
fn project_after_an_interrupted_install(
    dependencies: &serde_json::Value,
    prior: PriorInstall,
) -> (tempfile::TempDir, std::path::PathBuf, AddMockedRegistry) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    append_workspace_yaml_key(
        &workspace,
        "allowBuilds",
        serde_json::json!({ "@pnpm.e2e/failing-postinstall": true }),
    );
    let write_dependencies = |dependencies: &serde_json::Value| {
        let manifest = serde_json::json!({ "dependencies": dependencies });
        fs::write(workspace.join("package.json"), manifest.to_string())
            .expect("write package.json");
    };
    write_dependencies(dependencies);
    prior.run(&workspace);
    let mut interrupted = dependencies.clone();
    interrupted["is-positive"] = "1.0.0".into();
    interrupted["@pnpm.e2e/failing-postinstall"] = "1.0.0".into();
    write_dependencies(&interrupted);
    rerun(&workspace)
        .with_arg("install")
        .assert()
        .failure();
    assert!(is_link(&workspace, "is-positive"), "the interrupted install must link is-positive");
    write_dependencies(dependencies);
    (root, workspace, npmrc_info)
}

/// Whether `node_modules/<name>` is a link, dangling or not.
fn is_link(workspace: &Path, name: &str) -> bool {
    pnpm_fs::read_symlink_dir(&workspace.join("node_modules").join(name)).is_ok()
}

fn link_users_own_package(workspace: &Path) {
    let target = workspace.join("users-own");
    fs::create_dir_all(&target).expect("create the user's package");
    pnpm_fs::symlink_dir(&target, &workspace.join("node_modules/users-own"))
        .expect("link the user's package");
}

#[test]
fn an_install_after_an_interrupted_one_removes_what_it_added() {
    let (root, workspace, npmrc_info) = project_after_an_interrupted_install(
        &serde_json::json!({ "is-negative": "1.0.0" }),
        PriorInstall::Finished,
    );
    link_users_own_package(&workspace);

    rerun(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(!is_link(&workspace, "is-positive"));
    assert!(!is_link(&workspace, "@pnpm.e2e/failing-postinstall"));
    assert!(is_link(&workspace, "is-negative"));
    assert!(is_link(&workspace, "users-own"), "pnpm must keep a link it did not make");

    drop((root, npmrc_info));
}

#[test]
fn an_install_after_an_interrupted_first_one_leaves_no_dangling_links() {
    let (root, workspace, npmrc_info) =
        project_after_an_interrupted_install(&serde_json::json!({}), PriorInstall::None);

    rerun(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(!is_link(&workspace, "is-positive"));
    assert!(!is_link(&workspace, "@pnpm.e2e/failing-postinstall"));

    drop((root, npmrc_info));
}

#[test]
fn an_interrupted_install_is_cleaned_up_after_switching_to_a_global_virtual_store() {
    let (root, workspace, npmrc_info) =
        project_after_an_interrupted_install(&serde_json::json!({}), PriorInstall::None);
    enable_gvs_in_workspace_yaml(&workspace, "");

    rerun(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(!is_link(&workspace, "is-positive"));

    drop((root, npmrc_info));
}

/// The filtered install must not vouch for the project it left alone.
#[test]
fn an_interrupted_install_is_cleaned_up_after_a_filtered_one() {
    for global_virtual_store in [false, true] {
        for prior in [PriorInstall::None, PriorInstall::Finished] {
            clean_up_an_interrupted_install_after_a_filtered_one(global_virtual_store, prior);
        }
    }
}

fn clean_up_an_interrupted_install_after_a_filtered_one(
    global_virtual_store: bool,
    prior: PriorInstall,
) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    if global_virtual_store {
        enable_gvs_in_workspace_yaml(&workspace, "");
    }
    append_workspace_yaml_key(&workspace, "packages", r#"["app", "other"]"#);
    append_workspace_yaml_key(
        &workspace,
        "allowBuilds",
        serde_json::json!({ "@pnpm.e2e/failing-postinstall": true }),
    );
    fs::write(workspace.join("package.json"), "{}").expect("write the root package.json");
    let write_project = |name: &str, dependencies: serde_json::Value| {
        let dir = workspace.join(name);
        fs::create_dir_all(&dir).expect("create the project");
        let manifest = serde_json::json!({ "name": name, "dependencies": dependencies });
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    };
    write_project("app", serde_json::json!({ "is-negative": "1.0.0" }));
    write_project("other", serde_json::json!({ "is-negative": "1.0.0" }));
    prior.run(&workspace);
    write_project(
        "app",
        serde_json::json!({
            "is-negative": "1.0.0",
            "is-positive": "1.0.0",
            "@pnpm.e2e/failing-postinstall": "1.0.0",
        }),
    );
    rerun(&workspace)
        .with_arg("install")
        .assert()
        .failure();
    let app = workspace.join("app");
    assert!(is_link(&app, "is-positive"), "the interrupted install must link is-positive");
    write_project("app", serde_json::json!({ "is-negative": "1.0.0" }));

    rerun(&workspace)
        .with_args(["--filter", "other", "install"])
        .assert()
        .success();
    rerun(&workspace)
        .with_arg("install")
        .assert()
        .success();

    dbg!(global_virtual_store, prior);
    assert!(!is_link(&app, "is-positive"));
    assert!(is_link(&app, "is-negative"));

    drop((root, npmrc_info));
}

#[test]
fn a_forced_install_removes_links_into_the_virtual_store_that_the_lockfile_lacks() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(workspace.join("package.json"), r#"{"dependencies":{"is-negative":"1.0.0"}}"#)
        .expect("write package.json");
    rerun(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let slot_package =
        workspace.join("node_modules/.pnpm/is-negative@1.0.0/node_modules/is-negative");
    pnpm_fs::symlink_dir(&slot_package, &workspace.join("node_modules/leftover"))
        .expect("link the leftover");
    link_users_own_package(&workspace);

    rerun(&workspace)
        .with_args(["install", "--force"])
        .assert()
        .success();

    assert!(!is_link(&workspace, "leftover"));
    assert!(is_link(&workspace, "is-negative"));
    assert!(is_link(&workspace, "users-own"), "pnpm must keep a link it did not make");

    drop((root, npmrc_info));
}
