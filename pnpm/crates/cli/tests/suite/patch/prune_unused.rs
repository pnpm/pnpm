use super::{
    IS_POSITIVE_PATCH,
    pacquet,
    read_wanted_lockfile,
};
use crate::_utils::append_workspace_yaml_key;
use assert_cmd::assert::OutputAssertExt;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};
use tempfile::TempDir;

/// A project that depends on `is-positive@1.0.0`, with one patch file per
/// name in `patch_files` and `patched_dependencies` appended to its
/// `pnpm-workspace.yaml`.
fn setup_project(
    patch_files: &[&str],
    patched_dependencies: &str,
) -> (TempDir, PathBuf, AddMockedRegistry) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "is-positive": "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
    fs::create_dir_all(workspace.join("patches")).expect("create patches dir");
    for patch_file in patch_files {
        fs::write(workspace.join("patches").join(patch_file), IS_POSITIVE_PATCH)
            .expect("write patch file");
    }
    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str(patched_dependencies);
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");
    (root, workspace, npmrc_info)
}

fn patched_dependencies_block(workspace: &Path) -> String {
    let workspace_yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace yaml");
    workspace_yaml
        .find("patchedDependencies:")
        .map(|start| workspace_yaml[start..].to_string())
        .unwrap_or_default()
}

fn lockfile_patch_keys(workspace: &Path) -> Vec<String> {
    read_wanted_lockfile(workspace).patched_dependencies
        .into_iter()
        .flat_map(std::collections::BTreeMap::into_keys)
        .collect()
}

#[test]
fn install_prunes_an_unused_patch_and_its_file() {
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch", "is-negative@1.0.0.patch"],
        concat!(
            "patchedDependencies:\n",
            "  unused: prune\n",
            "  rules:\n",
            "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
            "    is-negative@1.0.0: patches/is-negative@1.0.0.patch\n",
        ),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let output = pacquet(&workspace, ["install"]).output().expect("run install");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stdout={stdout}, stderr={stderr}");
    assert!(
        stdout.contains("Removed the unused patches: is-negative@1.0.0"),
        "stdout={stdout}, stderr={stderr}",
    );
    assert_eq!(
        patched_dependencies_block(&workspace),
        concat!(
            "patchedDependencies:\n",
            "  unused: prune\n",
            "  rules:\n",
            "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
        ),
    );
    assert!(!workspace.join("patches/is-negative@1.0.0.patch").exists());
    assert!(workspace.join("patches/is-positive@1.0.0.patch").exists());
    assert_eq!(lockfile_patch_keys(&workspace), ["is-positive@1.0.0"]);
    let patched = fs::read_to_string(workspace.join("node_modules/is-positive/index.js")).unwrap();
    assert!(patched.contains("// patched"), "patched install: {patched}");

    pacquet(&workspace, ["install"]).assert().success();
    assert_eq!(lockfile_patch_keys(&workspace), ["is-positive@1.0.0"]);
    pacquet(&workspace, ["install", "--frozen-lockfile"]).assert().success();

    drop((root, mock_instance));
}

#[test]
fn update_prunes_the_patch_of_the_version_it_replaces() {
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch"],
        concat!(
            "patchedDependencies:\n",
            "  is-positive@1.0.0:\n",
            "    path: patches/is-positive@1.0.0.patch\n",
            "    unused: prune\n",
        ),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    pacquet(&workspace, ["install"]).assert().success();
    assert_eq!(lockfile_patch_keys(&workspace), ["is-positive@1.0.0"]);

    pacquet(&workspace, ["update", "--latest"]).assert().success();

    assert_eq!(patched_dependencies_block(&workspace), "");
    assert!(!workspace.join("patches").exists(), "the emptied patches dir is removed");
    assert_eq!(lockfile_patch_keys(&workspace), Vec::<String>::new());
    pacquet(&workspace, ["install", "--frozen-lockfile"]).assert().success();

    drop((root, mock_instance));
}

#[test]
fn install_prunes_a_patch_that_a_manifest_edit_left_unused() {
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch"],
        concat!(
            "patchedDependencies:\n",
            "  unused: prune\n",
            "  rules:\n",
            "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
        ),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    pacquet(&workspace, ["install"]).assert().success();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "is-negative": "1.0.0" } }).to_string(),
    )
    .expect("rewrite package.json");

    pacquet(&workspace, ["install"]).assert().success();

    assert_eq!(
        patched_dependencies_block(&workspace),
        "patchedDependencies:\n  unused: prune\n  rules: {}\n",
    );
    assert!(!workspace.join("patches/is-positive@1.0.0.patch").exists());
    assert_eq!(lockfile_patch_keys(&workspace), Vec::<String>::new());
    pacquet(&workspace, ["install", "--frozen-lockfile"]).assert().success();

    drop((root, mock_instance));
}

#[test]
fn remove_prunes_the_patch_of_the_removed_dependency() {
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch"],
        concat!(
            "patchedDependencies:\n",
            "  unused: prune\n",
            "  rules:\n",
            "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
        ),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    pacquet(&workspace, ["install"]).assert().success();

    pacquet(&workspace, ["remove", "is-positive"]).assert().success();

    assert_eq!(
        patched_dependencies_block(&workspace),
        "patchedDependencies:\n  unused: prune\n  rules: {}\n",
    );
    assert!(!workspace.join("patches/is-positive@1.0.0.patch").exists());
    assert_eq!(lockfile_patch_keys(&workspace), Vec::<String>::new());

    drop((root, mock_instance));
}

#[test]
fn a_per_patch_prune_policy_leaves_other_unused_patches_and_shared_files() {
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch", "ignored.patch"],
        concat!(
            "patchedDependencies:\n",
            "  unused: ignore\n",
            "  rules:\n",
            "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
            "    is-negative@1.0.0:\n",
            "      path: patches/is-positive@1.0.0.patch\n",
            "      unused: prune\n",
            "    is-odd@1.0.0: patches/ignored.patch\n",
        ),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pacquet(&workspace, ["install"]).assert().success();

    assert_eq!(
        patched_dependencies_block(&workspace),
        concat!(
            "patchedDependencies:\n",
            "  unused: ignore\n",
            "  rules:\n",
            "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
            "    is-odd@1.0.0: patches/ignored.patch\n",
        ),
    );
    assert!(workspace.join("patches/is-positive@1.0.0.patch").exists());
    assert!(workspace.join("patches/ignored.patch").exists());
    assert_eq!(lockfile_patch_keys(&workspace), ["is-odd@1.0.0", "is-positive@1.0.0"]);

    drop((root, mock_instance));
}

#[test]
fn an_unused_patch_is_pruned_from_the_included_file_that_declares_it() {
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch", "is-negative@1.0.0.patch"],
        "include:\n  ./patches/patches.yaml: [patchedDependencies, patchedDependencies.unused]\n",
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("patches/patches.yaml"),
        concat!(
            "patchedDependencies:\n",
            "  unused: prune\n",
            "  rules:\n",
            "    is-positive@1.0.0: is-positive@1.0.0.patch\n",
            "    is-negative@1.0.0: is-negative@1.0.0.patch\n",
        ),
    )
    .expect("write included file");

    pacquet(&workspace, ["install"]).assert().success();

    assert_eq!(
        fs::read_to_string(workspace.join("patches/patches.yaml")).expect("read included file"),
        concat!(
            "patchedDependencies:\n",
            "  unused: prune\n",
            "  rules:\n",
            "    is-positive@1.0.0: is-positive@1.0.0.patch\n",
        ),
    );
    assert!(!workspace.join("patches/is-negative@1.0.0.patch").exists());
    assert_eq!(lockfile_patch_keys(&workspace), ["is-positive@1.0.0"]);

    drop((root, mock_instance));
}

#[test]
fn a_lockfile_only_install_prunes_an_unused_patch() {
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch", "is-negative@1.0.0.patch"],
        concat!(
            "patchedDependencies:\n",
            "  unused: prune\n",
            "  rules:\n",
            "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
            "    is-negative@1.0.0: patches/is-negative@1.0.0.patch\n",
        ),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pacquet(&workspace, ["install", "--lockfile-only"]).assert().success();

    assert_eq!(
        patched_dependencies_block(&workspace),
        concat!(
            "patchedDependencies:\n",
            "  unused: prune\n",
            "  rules:\n",
            "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
        ),
    );
    assert!(!workspace.join("patches/is-negative@1.0.0.patch").exists());
    assert_eq!(lockfile_patch_keys(&workspace), ["is-positive@1.0.0"]);

    drop((root, mock_instance));
}

#[test]
fn a_dry_run_keeps_an_unused_patch() {
    let patched_dependencies = concat!(
        "patchedDependencies:\n",
        "  unused: prune\n",
        "  rules:\n",
        "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
        "    is-negative@1.0.0: patches/is-negative@1.0.0.patch\n",
    );
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch", "is-negative@1.0.0.patch"],
        patched_dependencies,
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pacquet(&workspace, ["install", "--dry-run"]).assert().success();

    assert_eq!(patched_dependencies_block(&workspace), patched_dependencies);
    assert!(workspace.join("patches/is-negative@1.0.0.patch").exists());

    drop((root, mock_instance));
}

#[test]
fn an_install_without_a_lockfile_keeps_an_unused_patch() {
    let patched_dependencies = concat!(
        "patchedDependencies:\n",
        "  unused: prune\n",
        "  rules:\n",
        "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
        "    is-negative@1.0.0: patches/is-negative@1.0.0.patch\n",
    );
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch", "is-negative@1.0.0.patch"],
        patched_dependencies,
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "lockfile", "false");

    pacquet(&workspace, ["install"]).assert().success();

    assert!(patched_dependencies_block(&workspace).starts_with(patched_dependencies));
    assert!(workspace.join("patches/is-negative@1.0.0.patch").exists());

    drop((root, mock_instance));
}

#[test]
fn a_frozen_install_keeps_an_unused_patch() {
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch", "is-negative@1.0.0.patch"],
        concat!(
            "patchedDependencies:\n",
            "  unused: ignore\n",
            "  rules:\n",
            "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
            "    is-negative@1.0.0: patches/is-negative@1.0.0.patch\n",
        ),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    pacquet(&workspace, ["install"]).assert().success();
    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let workspace_yaml = fs::read_to_string(&workspace_yaml_path)
        .expect("read pnpm-workspace.yaml")
        .replace("unused: ignore", "unused: prune");
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    pacquet(&workspace, ["install", "--frozen-lockfile"]).assert().success();

    assert!(patched_dependencies_block(&workspace).contains("is-negative@1.0.0"));
    assert!(workspace.join("patches/is-negative@1.0.0.patch").exists());
    assert_eq!(lockfile_patch_keys(&workspace), ["is-negative@1.0.0", "is-positive@1.0.0"]);

    drop((root, mock_instance));
}

#[test]
fn per_project_lockfiles_warn_about_an_unused_patch_and_keep_it() {
    let patched_dependencies = concat!(
        "patchedDependencies:\n",
        "  unused: prune\n",
        "  rules:\n",
        "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
        "    is-negative@1.0.0: patches/is-negative@1.0.0.patch\n",
    );
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch", "is-negative@1.0.0.patch"],
        patched_dependencies,
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "sharedWorkspaceLockfile", "false");
    append_workspace_yaml_key(&workspace, "packages", "['.']");

    let output = pacquet(&workspace, ["install"]).output().expect("run install");

    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.status.success(), "{combined}");
    assert!(
        combined.contains("The following patches were not used: is-negative@1.0.0"),
        "{combined}",
    );
    assert!(patched_dependencies_block(&workspace).contains("is-negative@1.0.0"));
    assert!(workspace.join("patches/is-negative@1.0.0.patch").exists());

    drop((root, mock_instance));
}

#[test]
fn pruning_rejects_delegated_resolution_before_contacting_the_server() {
    let (root, workspace, npmrc_info) = setup_project(
        &["is-positive@1.0.0.patch"],
        concat!(
            "patchedDependencies:\n",
            "  unused: prune\n",
            "  rules:\n",
            "    is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
        ),
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let output =
        pacquet(&workspace, ["install", "--pnpr-server", "http://127.0.0.1:1", "--lockfile-only"])
            .output()
            .expect("run install");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("ERR_PNPM_PRUNE_UNUSED_PATCHES_WITH_PNPR_SERVER"), "{stderr}");

    drop((root, mock_instance));
}
