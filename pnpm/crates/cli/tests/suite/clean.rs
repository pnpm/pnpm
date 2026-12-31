use assert_cmd::{
    assert::OutputAssertExt as _,
    cargo::CommandCargoExt,
};
use command_extra::CommandExtra;
use pnpm_store_dir::StoreDir;
use pnpm_testing_utils_registry::{
    bin::CommandTempCwd,
    command_env::CommandTestExt,
};
use std::{
    fs,
    io,
    path::Path,
    process::{
        Command,
        Stdio,
    },
};

/// Create `dir/node_modules/<name>/package.json` so the directory
/// looks like an installed package that `clean` must remove.
pub(super) fn seed_package(node_modules: &Path, name: &str) {
    let pkg_dir = node_modules.join(name);
    fs::create_dir_all(&pkg_dir).expect("create package dir");
    fs::write(pkg_dir.join("package.json"), "{}").expect("write package manifest");
}

#[test]
fn clean_removes_packages_and_pnpm_entries_but_preserves_non_pnpm_dotfiles() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    let node_modules = workspace.join("node_modules");
    fs::create_dir_all(&node_modules).expect("create node_modules");
    seed_package(&node_modules, "lodash");
    fs::create_dir_all(node_modules.join(".pnpm")).expect("create .pnpm");
    fs::create_dir_all(node_modules.join(".cache")).expect("create .cache");
    fs::write(node_modules.join(".cache").join("data"), "x").expect("write .cache/data");
    fs::write(node_modules.join(".modules.yaml"), "{}").expect("write .modules.yaml");
    let task_run_state = node_modules.join(".pnpm-task-run-state-v1");
    fs::create_dir_all(&task_run_state).expect("create the task run state directory");
    fs::write(task_run_state.join("latest.json"), "{}").expect("write latest.json");

    let output = pacquet
        .with_args(["clean"])
        .output()
        .expect("run pacquet clean");
    assert!(output.status.success(), "pacquet clean should succeed");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Removing node_modules"), "expected Removing node_modules: {stdout}");

    // Regular packages and pnpm hidden entries are gone.
    assert!(!node_modules.join("lodash").exists(), "lodash package should be removed");
    assert!(!node_modules.join(".pnpm").exists(), ".pnpm should be removed");
    assert!(!node_modules.join(".modules.yaml").exists(), ".modules.yaml should be removed");
    assert!(!task_run_state.exists(), "the task run state should be removed");

    // Non-pnpm dotfiles (e.g. .cache) are preserved, along with the
    // node_modules directory itself.
    assert!(node_modules.join(".cache").exists(), ".cache should be preserved");
    assert!(node_modules.exists(), "node_modules directory should remain");

    drop(root);
}

/// `clean` announces each removal before making it, so a closed stdout
/// must not stop it halfway (pnpm/tasks#132).
#[test]
fn clean_finishes_when_stdout_is_closed() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let node_modules = workspace.join("node_modules");
    seed_package(&node_modules, "lodash");
    fs::write(workspace.join("pnpm-lock.yaml"), "").expect("write pnpm-lock.yaml");
    let (stdout_reader, stdout_writer) = io::pipe().expect("create stdout pipe");
    drop(stdout_reader);

    let output = pacquet
        .with_args(["clean", "--lockfile"])
        .with_stdout(Stdio::from(stdout_writer))
        .output()
        .expect("run pacquet clean");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(!node_modules.join("lodash").exists(), "lodash package should be removed");
    assert!(!workspace.join("pnpm-lock.yaml").exists(), "the lockfile should be removed");

    drop(root);
}

/// The real isolated-linker layout: `node_modules/<name>` is a link
/// (symlink or junction) into `.pnpm`. `.pnpm` sorts before the package
/// names, so by the time `clean` reaches the link it dangles, removal
/// must unlink it rather than follow it
/// ([pnpm/pnpm#13694](https://github.com/pnpm/pnpm/issues/13694)).
#[test]
fn clean_removes_package_links_into_the_virtual_store() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    let node_modules = workspace.join("node_modules");
    let store_pkg_dir = node_modules
        .join(".pnpm")
        .join("greenly@1.0.0")
        .join("node_modules");
    seed_package(&store_pkg_dir, "greenly");
    pnpm_fs::symlink_dir(&store_pkg_dir.join("greenly"), &node_modules.join("greenly"))
        .expect("link the package into node_modules");

    let output = pacquet
        .with_args(["clean"])
        .output()
        .expect("run pacquet clean");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "pacquet clean should succeed: {stderr}");

    let virtual_store_metadata = fs::symlink_metadata(node_modules.join(".pnpm"));
    assert!(
        matches!(
            &virtual_store_metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        ),
        ".pnpm should be removed, got {virtual_store_metadata:?}",
    );
    let link_metadata = fs::symlink_metadata(node_modules.join("greenly"));
    assert!(
        matches!(&link_metadata, Err(error) if error.kind() == std::io::ErrorKind::NotFound),
        "the package link should be removed, got {link_metadata:?}",
    );

    drop(root);
}

#[test]
fn clean_handles_missing_node_modules_gracefully() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();

    let output = pacquet
        .with_args(["clean"])
        .output()
        .expect("run pacquet clean");
    assert!(output.status.success(), "pacquet clean should succeed with no node_modules");

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.is_empty(), "nothing should be printed: {stdout}");

    drop(root);
}

#[test]
fn clean_preserves_lockfile_by_default() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    let lockfile = workspace.join("pnpm-lock.yaml");
    fs::write(&lockfile, "lockfileVersion: '9.0'\n").expect("write lockfile");

    let output = pacquet
        .with_args(["clean"])
        .output()
        .expect("run pacquet clean");
    assert!(output.status.success(), "pacquet clean should succeed");

    assert!(lockfile.exists(), "pnpm-lock.yaml should be preserved by default");

    drop(root);
}

#[test]
fn clean_lockfile_removes_lockfile() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    let lockfile = workspace.join("pnpm-lock.yaml");
    fs::write(&lockfile, "lockfileVersion: '9.0'\n").expect("write lockfile");

    let output = pacquet
        .with_args(["clean", "--lockfile"])
        .output()
        .expect("run pacquet clean --lockfile");
    assert!(output.status.success(), "pacquet clean --lockfile should succeed");

    assert!(!lockfile.exists(), "pnpm-lock.yaml should be removed with --lockfile");

    drop(root);
}

/// `pnpm ci` never removes the lockfile. `--lockfile` and
/// `--config.lockfile=true` name the `lockfile` setting, so the install
/// still runs frozen from the existing lockfile.
#[test]
fn ci_keeps_the_lockfile_when_the_lockfile_setting_is_given() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let dependency = workspace.join("dependency");
    fs::create_dir_all(&dependency).expect("create the local dependency");
    fs::write(dependency.join("package.json"), r#"{"name":"local-dependency","version":"1.0.0"}"#)
        .expect("write the local dependency manifest");
    fs::write(
        workspace.join("package.json"),
        r#"{"dependencies":{"local-dependency":"file:dependency"}}"#,
    )
    .expect("write the project manifest");
    let store_dir = root.path().join("store");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("storeDir: {}\n", serde_json::to_string(&store_dir).expect("quote the store dir")),
    )
    .expect("write pnpm-workspace.yaml");
    let output = pacquet
        .with_args(["install"])
        .output()
        .expect("run pnpm install");
    assert!(output.status.success(), "{output:?}");
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).expect("read the lockfile");

    for flag in ["--lockfile", "--config.lockfile=true"] {
        let output = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&workspace)
            .without_ambient_pnpm_config()
            .with_args(["ci", flag])
            .output()
            .expect("run pnpm ci");
        assert!(output.status.success(), "pnpm ci {flag} should succeed: {output:?}");
        assert_eq!(
            fs::read_to_string(&lockfile_path).expect("the lockfile must survive pnpm ci"),
            lockfile,
            "pnpm ci {flag} must leave the lockfile unchanged",
        );
        assert!(
            workspace.join("node_modules/local-dependency/package.json").exists(),
            "pnpm ci {flag} should install the dependency",
        );
    }

    drop(root);
}

fn write_workspace(workspace: &Path, settings: &str) {
    fs::write(workspace.join("pnpm-workspace.yaml"), format!("packages:\n  - pkg1\n{settings}"))
        .expect("write pnpm-workspace.yaml");
    let pkg1 = workspace.join("pkg1");
    fs::create_dir_all(&pkg1).expect("create pkg1");
    fs::write(pkg1.join("package.json"), "{}").expect("write pkg1 manifest");
    fs::write(workspace.join("package.json"), "{}").expect("write root manifest");
}

/// Every project's own modules dir is cleaned no matter which directory
/// the command runs from
/// ([pnpm/pnpm#14239](https://github.com/pnpm/pnpm/issues/14239)).
#[test]
fn clean_from_a_workspace_subdirectory_cleans_every_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    write_workspace(&workspace, "");
    seed_package(&workspace.join("node_modules"), "a");
    seed_package(&workspace.join("pkg1").join("node_modules"), "b");

    let output = pacquet
        .with_args(["clean", "--dir", "pkg1"])
        .output()
        .expect("run pacquet clean");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "pacquet clean should succeed: {stderr}");

    assert!(
        !workspace
            .join("node_modules")
            .join("a")
            .exists(),
        "root package removed",
    );
    assert!(
        !workspace
            .join("pkg1")
            .join("node_modules")
            .join("b")
            .exists(),
        "pkg1 package removed",
    );

    drop(root);
}

/// A custom `modulesDir` is resolved against each project directory too.
#[test]
fn clean_from_a_workspace_subdirectory_honors_a_custom_modules_dir() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    write_workspace(&workspace, "modulesDir: custom_nm\n");
    seed_package(&workspace.join("custom_nm"), "a");
    seed_package(&workspace.join("pkg1").join("custom_nm"), "b");

    let output = pacquet
        .with_args(["clean", "--dir", "pkg1"])
        .output()
        .expect("run pacquet clean");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "pacquet clean should succeed: {stderr}");

    assert!(
        !workspace
            .join("custom_nm")
            .join("a")
            .exists(),
        "root package removed",
    );
    assert!(
        !workspace
            .join("pkg1")
            .join("custom_nm")
            .join("b")
            .exists(),
        "pkg1 package removed",
    );

    drop(root);
}

#[test]
fn clean_works_in_a_workspace() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - pkg1\n  - pkg2\n")
        .expect("write pnpm-workspace.yaml");
    let pkg1 = workspace.join("pkg1");
    let pkg2 = workspace.join("pkg2");
    fs::create_dir_all(&pkg1).expect("create pkg1");
    fs::create_dir_all(&pkg2).expect("create pkg2");
    fs::write(pkg1.join("package.json"), "{}").expect("write pkg1 manifest");
    fs::write(pkg2.join("package.json"), "{}").expect("write pkg2 manifest");
    seed_package(&pkg1.join("node_modules"), "a");
    seed_package(&pkg2.join("node_modules"), "b");

    let output = pacquet
        .with_args(["clean"])
        .output()
        .expect("run pacquet clean");
    assert!(output.status.success(), "pacquet clean should succeed");

    let stdout = String::from_utf8_lossy(&output.stdout);
    // `pnpm` prints the module dir relative to the cwd with the platform's
    // path separator (via `path.relative`), so build the expected text the
    // same way rather than hard-coding a `/`.
    let expected_pkg1 = format!("Removing {}", Path::new("pkg1").join("node_modules").display());
    let expected_pkg2 = format!("Removing {}", Path::new("pkg2").join("node_modules").display());
    assert!(stdout.contains(&expected_pkg1), "expected pkg1: {stdout}");
    assert!(stdout.contains(&expected_pkg2), "expected pkg2: {stdout}");
    assert!(
        !pkg1
            .join("node_modules")
            .join("a")
            .exists(),
        "pkg1 package removed",
    );
    assert!(
        !pkg2
            .join("node_modules")
            .join("b")
            .exists(),
        "pkg2 package removed",
    );

    drop(root);
}

#[test]
fn clean_respects_the_scope_of_pnp_loaders() {
    for shared in [true, false] {
        let CommandTempCwd { root: _root, workspace, .. } = CommandTempCwd::init();
        write_workspace(&workspace, &format!("nodeLinker: pnp\nsharedWorkspaceLockfile: {shared}"));
        let root_loader = workspace.join(".pnp.cjs");
        let member_loader = workspace.join("pkg1/.pnp.cjs");
        fs::write(&root_loader, "").unwrap();
        if !shared {
            fs::write(&member_loader, "").unwrap();
        }
        crate::_utils::pnpm_in(&workspace)
            .with_args(["--filter", "./pkg1", "clean"])
            .assert()
            .success();
        assert!(root_loader.is_file());
        assert!(!member_loader.exists());
        crate::_utils::pnpm_in(&workspace)
            .with_arg("clean")
            .assert()
            .success();
        assert!(!root_loader.exists());
    }
}

/// Under a global virtual store the custom directory is the shared store's
/// root, and `clean` removes it too.
#[test]
fn clean_removes_custom_virtual_store_dir_inside_the_project() {
    for (global_virtual_store, directory) in
        [(false, ".pnpm-store"), (true, ".pnpm-store"), (false, "node_modules/.custom")]
    {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        fs::write(
            workspace.join("pnpm-workspace.yaml"),
            format!(
                "virtualStoreType: {}\nvirtualStoreDir: {directory}\npackages:\n  - .\n",
                if global_virtual_store { "global" } else { "project" },
            ),
        )
        .expect("write pnpm-workspace.yaml");
        fs::write(workspace.join("package.json"), "{}").expect("write root manifest");
        let node_modules = workspace.join("node_modules");
        fs::create_dir_all(&node_modules).expect("create node_modules");
        seed_package(&node_modules, "lodash");
        let virtual_store = workspace.join(directory);
        fs::create_dir_all(&virtual_store).expect("create custom virtual store");

        let output = pacquet
            .with_args(["clean"])
            .output()
            .expect("run pacquet clean");
        assert!(output.status.success(), "pacquet clean should succeed");

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(
                &format!("Removing {}", std::path::PathBuf::from(directory).display()).replace(
                    '/',
                    std::path::MAIN_SEPARATOR_STR
                )
            ),
            "expected custom store removal (global virtual store: {global_virtual_store}): {stdout}",
        );
        assert!(!virtual_store.exists(), "custom virtual store should be removed");
        assert!(!node_modules.join("lodash").exists(), "packages removed");

        drop(root);
    }
}

/// `globalVirtualStoreDir` names the shared store's root, with or without
/// `virtualStoreDir`, so `clean` removes the store it names.
#[test]
fn clean_removes_the_configured_global_virtual_store_dir() {
    for virtual_store_dir in ["", "virtualStoreDir: .unused-links\n"] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        fs::write(
            workspace.join("pnpm-workspace.yaml"),
            format!(
                "virtualStoreType: global\n{virtual_store_dir}globalVirtualStoreDir: .shared-links\npackages:\n  - .\n",
            ),
        )
        .expect("write pnpm-workspace.yaml");
        fs::write(workspace.join("package.json"), "{}").expect("write root manifest");
        let unused_store = workspace.join(".unused-links");
        let shared_store = workspace.join(".shared-links");
        fs::create_dir_all(&unused_store).expect("create unused store");
        fs::create_dir_all(&shared_store).expect("create shared store");

        let output = pacquet
            .with_args(["clean"])
            .output()
            .expect("run pacquet clean");
        assert!(output.status.success(), "pacquet clean should succeed");

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("Removing .shared-links"),
            "expected shared store removal with {virtual_store_dir:?}: {stdout}",
        );
        assert!(!shared_store.exists(), "the shared store should be removed");
        assert!(unused_store.exists(), "a directory pnpm did not populate should be kept");

        drop(root);
    }
}

/// The default global virtual store lives under the store directory, which
/// `clean` leaves alone even when the store sits inside the project.
#[test]
fn clean_keeps_the_default_global_virtual_store_inside_the_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "virtualStoreType: global\nstoreDir: .pnpm-store\npackages:\n  - .\n",
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(workspace.join("package.json"), "{}").expect("write root manifest");
    let links = StoreDir::from(workspace.join(".pnpm-store")).links();
    fs::create_dir_all(&links).expect("create the global virtual store");

    let output = pacquet
        .with_args(["clean"])
        .output()
        .expect("run pacquet clean");
    assert!(output.status.success(), "pacquet clean should succeed");

    assert!(links.exists(), "the default global virtual store must be kept");

    drop(root);
}

/// A store setting of `.` names the project itself, which `clean` never
/// removes.
#[test]
fn clean_keeps_the_project_when_a_virtual_store_setting_names_it() {
    for settings in [
        "virtualStoreDir: .\n",
        "virtualStoreType: global\nvirtualStoreDir: .pnpm-store\nglobalVirtualStoreDir: .\n",
    ] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        fs::write(workspace.join("pnpm-workspace.yaml"), format!("{settings}packages:\n  - .\n"))
            .expect("write pnpm-workspace.yaml");
        fs::write(workspace.join("package.json"), "{}").expect("write root manifest");

        let output = pacquet
            .with_args(["clean"])
            .output()
            .expect("run pacquet clean");
        assert!(output.status.success(), "pacquet clean should succeed");

        assert!(
            workspace.join("package.json").exists(),
            "the project must be kept with {settings:?}",
        );

        drop(root);
    }
}

/// A store path that only looks contained, because it runs through a
/// symlink pointing out of the project, is not removed.
#[test]
fn clean_does_not_follow_a_symlinked_parent_out_of_the_project() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    let outside = root.path().join("outside");
    let outside_store = outside.join("store");
    fs::create_dir_all(&outside_store).expect("create a directory outside the project");
    pnpm_fs::symlink_dir(&outside, &workspace.join("escape")).expect("link out of the project");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "virtualStoreDir: escape/store\npackages:\n  - .\n",
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(workspace.join("package.json"), "{}").expect("write root manifest");

    let output = pacquet
        .with_args(["clean"])
        .output()
        .expect("run pacquet clean");
    assert!(output.status.success(), "pacquet clean should succeed");

    assert!(outside_store.exists(), "a directory outside the project must be kept");

    drop(root);
}

#[test]
fn clean_does_not_remove_virtual_store_dir_outside_the_project_root() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    let outside = workspace
        .parent()
        .unwrap()
        .join("outside-store");
    fs::create_dir_all(&outside).expect("create store outside root");

    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "virtualStoreDir: ../outside-store\npackages:\n  - .\n",
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(workspace.join("package.json"), "{}").expect("write root manifest");
    let node_modules = workspace.join("node_modules");
    fs::create_dir_all(&node_modules).expect("create node_modules");
    seed_package(&node_modules, "lodash");

    let output = pacquet
        .with_args(["clean"])
        .output()
        .expect("run pacquet clean");
    assert!(output.status.success(), "pacquet clean should succeed");

    assert!(outside.exists(), "virtual store outside root must be left alone");

    drop(root);
}

/// Script-override tests drive `/bin/sh` lifecycle scripts, so the whole
/// module is Unix-only.
#[cfg(unix)]
mod scripts {
    use super::seed_package;
    use command_extra::CommandExtra;
    use pnpm_testing_utils_registry::bin::CommandTempCwd;
    use std::{
        fs,
        path::Path,
    };

    fn write_manifest(dir: &Path, scripts: &serde_json::Value) {
        let manifest = serde_json::json!({
            "name": "test-pkg",
            "version": "1.0.0",
            "scripts": scripts,
        });
        fs::write(dir.join("package.json"), manifest.to_string()).expect("write package.json");
    }

    #[test]
    fn clean_runs_the_clean_script_when_present() {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        write_manifest(&workspace, &serde_json::json!({ "clean": "echo script-clean-ran" }));
        let node_modules = workspace.join("node_modules");
        fs::create_dir_all(&node_modules).expect("create node_modules");
        seed_package(&node_modules, "lodash");

        let output = pacquet
            .with_args(["clean", "dist"])
            .output()
            .expect("run pacquet clean");
        assert!(output.status.success(), "pacquet clean should succeed");

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout
                .lines()
                .any(|line| line == "script-clean-ran dist"),
            "clean script should run: {stdout}",
        );
        // The built-in clean is overridden, so node_modules is untouched.
        assert!(
            node_modules.join("lodash").exists(),
            "node_modules must not be cleaned when a script overrides",
        );

        drop(root);
    }

    #[test]
    fn purge_runs_the_builtin_clean_when_only_a_clean_script_exists() {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        write_manifest(&workspace, &serde_json::json!({ "clean": "echo script-clean-ran" }));
        let node_modules = workspace.join("node_modules");
        fs::create_dir_all(&node_modules).expect("create node_modules");
        seed_package(&node_modules, "lodash");

        let output = pacquet
            .with_args(["purge"])
            .output()
            .expect("run pacquet purge");
        assert!(output.status.success(), "pacquet purge should succeed");

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.contains("script-clean-ran"),
            "purge must not run the clean script: {stdout}",
        );
        assert!(!node_modules.join("lodash").exists(), "purge built-in must clean node_modules");

        drop(root);
    }

    #[test]
    fn purge_runs_the_purge_script_when_present() {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        write_manifest(&workspace, &serde_json::json!({ "purge": "echo script-purge-ran" }));
        let node_modules = workspace.join("node_modules");
        fs::create_dir_all(&node_modules).expect("create node_modules");
        seed_package(&node_modules, "lodash");

        let output = pacquet
            .with_args(["purge"])
            .output()
            .expect("run pacquet purge");
        assert!(output.status.success(), "pacquet purge should succeed");

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("script-purge-ran"), "purge script should run: {stdout}");
        assert!(
            node_modules.join("lodash").exists(),
            "node_modules must not be cleaned when a script overrides",
        );

        drop(root);
    }

    /// [pnpm/pnpm#14226](https://github.com/pnpm/pnpm/issues/14226)
    #[test]
    fn pm_clean_runs_the_builtin_when_a_clean_script_exists() {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        write_manifest(&workspace, &serde_json::json!({ "clean": "echo script-clean-ran" }));
        let node_modules = workspace.join("node_modules");
        fs::create_dir_all(&node_modules).expect("create node_modules");
        seed_package(&node_modules, "lodash");

        let output = pacquet
            .with_args(["pm", "clean"])
            .output()
            .expect("run pacquet pm clean");
        assert!(output.status.success(), "pacquet pm clean should succeed");

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(!stdout.contains("script-clean-ran"), "the script must not run: {stdout}");
        assert!(!node_modules.join("lodash").exists(), "the built-in must clean node_modules");

        drop(root);
    }

    fn workspace_with_a_root_clean_script(workspace: &Path) {
        write_manifest(workspace, &serde_json::json!({ "clean": "echo script-clean-ran" }));
        fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
            .expect("write pnpm-workspace.yaml");
        let member = workspace.join("packages").join("a");
        fs::create_dir_all(&member).expect("create the workspace member");
        write_manifest(&member, &serde_json::json!({}));
        let node_modules = workspace.join("node_modules");
        fs::create_dir_all(&node_modules).expect("create node_modules");
        seed_package(&node_modules, "lodash");
    }

    #[test]
    fn clean_from_a_workspace_subdirectory_refuses_when_the_root_declares_the_script() {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        workspace_with_a_root_clean_script(&workspace);

        let output = pacquet
            .with_args(["clean", "--dir", "packages/a"])
            .output()
            .expect("run pacquet clean");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "pacquet clean should fail: {stderr}");
        assert!(stderr.contains("ERR_PNPM_SCRIPT_OVERRIDE_IN_WORKSPACE_ROOT"), "stderr={stderr}");

        drop(root);
    }

    #[test]
    fn pm_clean_runs_the_builtin_from_a_workspace_subdirectory() {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        workspace_with_a_root_clean_script(&workspace);

        let output = pacquet
            .with_args(["pm", "clean", "--dir", "packages/a"])
            .output()
            .expect("run pacquet pm clean");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "pacquet pm clean should succeed: {stderr}");
        assert!(
            !workspace
                .join("node_modules")
                .join("lodash")
                .exists(),
            "the built-in must clean node_modules",
        );

        drop(root);
    }
}

/// `clean` and `purge` only ever remove `node_modules`, so from a
/// directory holding just a `Cargo.toml` or a `pyproject.toml` they act on
/// the enclosing npm project. See
/// [pnpm/pnpm#14664](https://github.com/pnpm/pnpm/issues/14664).
#[test]
fn clean_removes_the_enclosing_npm_projects_modules() {
    for (manifest, contents) in [
        ("Cargo.toml", "[package]\nname = \"member\"\nversion = \"0.1.0\"\n"),
        ("pyproject.toml", "[project]\nname = 'member'\nversion = '1.0'\n"),
    ] {
        for command in ["clean", "purge"] {
            let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
            fs::write(workspace.join("package.json"), r#"{ "name": "root-pkg" }"#)
                .expect("write package.json");
            let node_modules = workspace.join("node_modules");
            fs::create_dir_all(&node_modules).expect("create node_modules");
            seed_package(&node_modules, "lodash");
            let member = workspace.join("member");
            fs::create_dir(&member).expect("create the member dir");
            fs::write(member.join(manifest), contents).expect("write the ecosystem manifest");

            let output = assert_cmd::Command::cargo_bin("pnpm")
                .expect("find the pnpm binary")
                .current_dir(&member)
                .args([command])
                .output()
                .expect("run pacquet in the member");
            assert!(
                output.status.success(),
                "pacquet {command} should succeed in the {manifest} member",
            );

            assert!(
                !node_modules.join("lodash").exists(),
                "{command} should have emptied the npm project's node_modules \
                 from the {manifest} member",
            );

            drop(root);
        }
    }
}

mod ci_and_workspace_scope;
mod ci_hooks_and_narrowed_scope;
mod ci_lockfile_dir_and_pnpr;
mod ci_virtual_store_plan;
mod containment;
mod modules_overlap_and_virtual_store;
