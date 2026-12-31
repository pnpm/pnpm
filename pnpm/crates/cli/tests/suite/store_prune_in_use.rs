//! `pnpm store prune` must keep the store files of every package a
//! registered project installed, including the packages that pnpm copied
//! into `node_modules`, which hold no hard link to the store.

use crate::{
    _utils::enable_gvs_in_workspace_yaml,
    install_runtimes::{
        prepare_workspace,
        runtime_fixture,
        write_runtime_lockfile,
        write_runtime_manifest,
    },
    patch::MARKER_PATCH,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_graph_hasher::{
    host_arch,
    host_platform,
};
use pnpm_store_dir::{
    PackageFilesIndex,
    StoreDir,
    StoreIndex,
};
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
    process::Command,
};

fn pnpm_at(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .without_ambient_pnpm_config()
        .without_env("PRUNE_TEST_SHARED")
        .without_env("PRUNE_TEST_CACHE_DIR")
}

fn write_manifest(workspace: &Path) {
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
                "is-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
}

fn append_workspace_yaml(workspace: &Path, text: &str) {
    let path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&path).expect("read pnpm-workspace.yaml");
    if !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    yaml.push_str(text);
    fs::write(&path, yaml).expect("write pnpm-workspace.yaml");
}

fn sorted_index_keys(store_dir: &StoreDir) -> Vec<String> {
    let mut keys = StoreIndex::open_readonly_in(store_dir)
        .expect("open the store index")
        .keys()
        .expect("read the store index keys");
    keys.sort();
    keys
}

fn is_positive_row(store_dir: &StoreDir) -> PackageFilesIndex {
    let index = StoreIndex::open_readonly_in(store_dir).expect("open the store index");
    let key = index
        .keys()
        .expect("read the store index keys")
        .into_iter()
        .find(|key| key.ends_with("\tis-positive@1.0.0"))
        .expect("a store index row for is-positive@1.0.0");
    index
        .get(&key)
        .expect("read the store index row")
        .expect("the row is present")
}

/// Every store file the row names: its base files and the files each
/// side-effects entry adds.
fn row_blob_paths(store_dir: &StoreDir, row: &PackageFilesIndex) -> Vec<PathBuf> {
    let side_effects_files = row.side_effects
        .iter()
        .flat_map(|side_effects| side_effects.values())
        .filter_map(|diff| diff.added.as_ref())
        .flat_map(|added| added.values());
    row.files
        .values()
        .chain(side_effects_files)
        .map(|info| {
            store_dir
                .cas_file_path_by_mode(&info.digest, info.mode)
                .expect("an index row holds hex digests")
        })
        .collect()
}

/// Every store file the rows under `keys` name.
fn blob_paths_of_rows(store_dir: &StoreDir, keys: &[String]) -> Vec<PathBuf> {
    let index = StoreIndex::open_readonly_in(store_dir).expect("open the store index");
    keys.iter()
        .flat_map(|key| {
            let row = index
                .get(key)
                .expect("read the store index row")
                .expect("the row is present");
            row_blob_paths(store_dir, &row)
        })
        .collect()
}

/// Prune from `dir`, outside any workspace, reading the store and cache
/// directories of the harness from `npmrc_info`.
fn prune_outside_the_workspace(dir: &Path, npmrc_info: &AddMockedRegistry) {
    let output = pnpm_at(dir)
        .with_env("PNPM_CONFIG_STORE_DIR", &npmrc_info.store_dir)
        .with_env("PNPM_CONFIG_CACHE_DIR", &npmrc_info.cache_dir)
        .with_args(["store", "prune"])
        .output()
        .expect("run store prune");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "store prune failed: {stderr}");
}

fn prune(workspace: &Path) {
    let output = pnpm_at(workspace)
        .with_args(["store", "prune"])
        .without_env("PRUNE_TEST_MODULES_DIR")
        .output()
        .expect("run store prune");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDERR:\n{stderr}\n");
    assert!(output.status.success(), "store prune failed: {stderr}");
}

/// A patched package gets its own copy of the files even under `hardlink`,
/// so no store file of it has a hard link outside the store. `hardlink`
/// keeps every other package linked on each platform, which `auto` does
/// not do on a copy-on-write filesystem.
#[test]
fn store_prune_keeps_the_files_of_a_patched_dependency() {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        mock_instance: _mock_instance,
        store_dir,
        ..
    } = npmrc_info;
    write_manifest(&workspace);
    fs::create_dir_all(workspace.join("patches")).expect("create the patches dir");
    fs::write(workspace.join("patches/is-positive@1.0.0.patch"), MARKER_PATCH)
        .expect("write the patch file");
    append_workspace_yaml(
        &workspace,
        concat!(
            "packageImportMethod: hardlink\n",
            "patchedDependencies:\n  is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
        ),
    );
    pnpm_at(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();

    let store_dir = StoreDir::new(store_dir);
    let row = is_positive_row(&store_dir);
    let patched_entries = row.side_effects
        .as_ref()
        .map_or(0, |side_effects| {
            side_effects
                .keys()
                .filter(|key| key.contains(";patch="))
                .count()
        });
    assert_eq!(patched_entries, 1, "the patch must be cached as a side-effects entry");
    let blob_paths = row_blob_paths(&store_dir, &row);
    let keys_before = sorted_index_keys(&store_dir);

    prune(&workspace);

    assert_eq!(sorted_index_keys(&store_dir), keys_before);
    let missing: Vec<_> = blob_paths
        .iter()
        .filter(|path| !path.exists())
        .collect();
    assert_eq!(missing, Vec::<&PathBuf>::new(), "store prune removed files the project uses");
}

/// With `packageImportMethod: copy` no store file has a hard link outside
/// the store, so the hard-link count alone marks every package unused.
#[test]
fn store_prune_keeps_every_package_installed_by_copy() {
    assert_prune_keeps_every_package_installed_by_copy(|_| {}, "node_modules/.pnpm/lock.yaml");
}

#[test]
fn store_prune_keeps_every_package_installed_by_copy_in_a_custom_virtual_store_dir() {
    assert_prune_keeps_every_package_installed_by_copy(
        |workspace| append_workspace_yaml(workspace, "virtualStoreDir: vs\n"),
        "vs/lock.yaml",
    );
}

#[test]
fn store_prune_keeps_every_package_installed_by_copy_in_a_custom_virtual_store_dir_without_a_lockfile()
 {
    assert_prune_keeps_every_package_installed_by_copy(
        |workspace| append_workspace_yaml(workspace, "virtualStoreDir: vs\nlockfile: false\n"),
        "vs/lock.yaml",
    );
}

#[test]
fn store_prune_keeps_every_package_installed_by_copy_in_a_custom_modules_dir() {
    assert_prune_keeps_every_package_installed_by_copy(
        |workspace| append_workspace_yaml(workspace, "modulesDir: pnpm_modules\n"),
        "pnpm_modules/.pnpm/lock.yaml",
    );
}

#[test]
fn store_prune_keeps_every_package_installed_by_copy_in_a_custom_modules_dir_with_grouped_lockfile_settings()
 {
    assert_prune_keeps_every_package_installed_by_copy(
        |workspace| {
            append_workspace_yaml(
                workspace,
                "modulesDir: pnpm_modules\nlockfile:\n  dir: lock\n  shared: false\n",
            );
        },
        "lock/pnpm_modules/.pnpm/lock.yaml",
    );
}

#[test]
fn store_prune_keeps_every_package_of_a_project_with_its_own_lockfile_in_a_workspace_level_modules_dir()
 {
    assert_prune_keeps_every_package_installed_by_copy(
        |workspace| move_dependencies_to_a_project_with_its_own_lockfile(workspace, ""),
        "project/pnpm_modules/.pnpm/lock.yaml",
    );
}

#[test]
fn store_prune_keeps_every_package_of_a_project_with_its_own_lockfile_in_a_package_configs_modules_dir()
 {
    assert_prune_keeps_every_package_installed_by_copy(
        |workspace| {
            move_dependencies_to_a_project_with_its_own_lockfile(
                workspace,
                "packageConfigs:\n  project:\n    modulesDir: project_modules\n",
            );
        },
        "project/project_modules/.pnpm/lock.yaml",
    );
}

#[test]
fn store_prune_keeps_every_package_of_a_project_with_its_own_lockfile_in_a_package_configs_modules_dir_with_grouped_lockfile_settings()
 {
    assert_prune_keeps_every_package_installed_by_copy(
        |workspace| {
            move_dependencies_to_a_project_with_lockfile_settings(
                workspace,
                "sharedWorkspaceLockfile: true\nlockfile:\n  shared: false\n",
                "packageConfigs:\n  project:\n    modulesDir: project_modules\n",
            );
        },
        "project/project_modules/.pnpm/lock.yaml",
    );
}

#[test]
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "`${VAR:-false}` is a workspace YAML placeholder"
)]
fn store_prune_keeps_every_package_of_a_project_with_its_own_lockfile_in_a_package_configs_modules_dir_with_placeholder_lockfile_settings()
 {
    assert_prune_keeps_every_package_installed_by_copy(
        |workspace| {
            move_dependencies_to_a_project_with_lockfile_settings(
                workspace,
                "sharedWorkspaceLockfile: true\nlockfile:\n  shared: ${PRUNE_TEST_SHARED:-false}\n",
                "packageConfigs:\n  project:\n    modulesDir: project_modules\n",
            );
        },
        "project/project_modules/.pnpm/lock.yaml",
    );
}

#[test]
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "`${PRUNE_TEST_CACHE_DIR}` is a workspace YAML placeholder"
)]
fn store_prune_ignores_unrelated_unresolved_placeholders() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        mock_instance: ref _mock_instance,
        ref store_dir,
        ..
    } = npmrc_info;
    write_manifest(&workspace);
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path).expect("read workspace yaml");
    let yaml = yaml
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("cacheDir:") {
                "cacheDir: ${PRUNE_TEST_CACHE_DIR}"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&yaml_path, format!("{yaml}\npackageImportMethod: copy\n"))
        .expect("write workspace yaml");
    pnpm_at(&workspace)
        .with_env("PRUNE_TEST_CACHE_DIR", workspace.join("cache"))
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    let store_dir = StoreDir::new(store_dir);
    let keys_before = sorted_index_keys(&store_dir);
    let blob_paths = blob_paths_of_rows(&store_dir, &keys_before);

    prune_outside_the_workspace(root.path(), &npmrc_info);

    assert_eq!(sorted_index_keys(&store_dir), keys_before);
    let missing: Vec<_> = blob_paths
        .iter()
        .filter(|path| !path.exists())
        .collect();
    assert_eq!(missing, Vec::<&PathBuf>::new(), "store prune removed files the project uses");
}

/// A workspace that shares one lockfile ignores `packageConfigs`, so the
/// prune does not read the project's manifest.
#[test]
fn store_prune_ignores_package_configs_and_the_manifest_in_a_workspace_with_a_shared_lockfile() {
    assert_prune_ignores_package_configs_and_the_manifest("");
}

#[test]
fn store_prune_ignores_package_configs_when_grouped_lockfile_dir_forces_a_shared_lockfile() {
    assert_prune_ignores_package_configs_and_the_manifest(
        "sharedWorkspaceLockfile: false\nlockfile:\n  dir: lock\n",
    );
}

fn assert_prune_ignores_package_configs_and_the_manifest(lockfile_settings: &str) {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        mock_instance: _mock_instance,
        store_dir,
        ..
    } = npmrc_info;
    write_manifest(&workspace);
    append_workspace_yaml(
        &workspace,
        &format!(
            "packageImportMethod: copy\npackageConfigs:\n  project:\n    modulesDir: project_modules\n{lockfile_settings}",
        ),
    );
    pnpm_at(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    fs::write(workspace.join("package.json"), "{").expect("break package.json");

    let store_dir = StoreDir::new(store_dir);
    let keys_before = sorted_index_keys(&store_dir);
    assert!(keys_before.len() > 1, "the install must index every package it fetched");

    prune(&workspace);

    assert_eq!(sorted_index_keys(&store_dir), keys_before);
}

fn move_dependencies_to_a_project_with_its_own_lockfile(workspace: &Path, workspace_yaml: &str) {
    move_dependencies_to_a_project_with_lockfile_settings(
        workspace,
        "sharedWorkspaceLockfile: false\n",
        workspace_yaml,
    );
}

fn move_dependencies_to_a_project_with_lockfile_settings(
    workspace: &Path,
    lockfile_settings: &str,
    workspace_yaml: &str,
) {
    let manifest = fs::read_to_string(workspace.join("package.json")).expect("read package.json");
    fs::create_dir(workspace.join("project")).expect("create the project directory");
    fs::write(
        workspace.join("project/package.json"),
        manifest.replacen('{', r#"{"name":"project","#, 1),
    )
    .expect("write project/package.json");
    fs::write(workspace.join("package.json"), r#"{"name":"root"}"#).expect("write package.json");
    append_workspace_yaml(
        workspace,
        &format!(
            "packages: [project]\n{lockfile_settings}modulesDir: pnpm_modules\n{workspace_yaml}",
        ),
    );
}

/// The project records the shared store as its `virtualStoreDir`, and the
/// install keeps the lockfile in `node_modules/.pnpm`.
#[test]
fn store_prune_keeps_every_package_installed_by_copy_in_the_global_virtual_store() {
    assert_prune_keeps_every_package_installed_by_copy(
        |workspace| enable_gvs_in_workspace_yaml(workspace, ""),
        "node_modules/.pnpm/lock.yaml",
    );
}

#[test]
fn store_prune_keeps_global_virtual_store_slots_from_a_custom_modules_dir() {
    assert_prune_keeps_global_virtual_store_slots(|workspace| {
        append_workspace_yaml(workspace, "modulesDir: pnpm_modules\n");
        workspace.join("pnpm_modules")
    });
}

#[test]
fn store_prune_keeps_global_virtual_store_packages_with_a_cli_only_modules_dir() {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance: _mock_instance, .. } = npmrc_info;
    write_manifest(&workspace);
    enable_gvs_in_workspace_yaml(&workspace, "");
    pnpm_at(&workspace)
        .with_args(["install", "--modules-dir=custom_modules", "--reporter=silent"])
        .assert()
        .success();
    let manifest = workspace.join("custom_modules/is-positive/package.json");
    let installed = fs::read(&manifest).expect("read the installed package");
    let target = dunce::canonicalize(&manifest).expect("resolve the installed package");

    prune(&workspace);

    assert_eq!(fs::read(&manifest).expect("the dependency link must remain valid"), installed);
    assert!(target.is_file(), "the global virtual store package must survive");
}

#[test]
fn store_prune_keeps_global_virtual_store_packages_with_a_cli_only_modules_dir_it_cannot_walk_to() {
    for modules_dir in ["../external_modules", ".deps"] {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        write_manifest(&workspace);
        enable_gvs_in_workspace_yaml(&workspace, "");
        pnpm_at(&workspace)
            .with_args(["install", &format!("--modules-dir={modules_dir}"), "--reporter=silent"])
            .assert()
            .success();
        let manifest = workspace.join(modules_dir).join("is-positive/package.json");
        let installed = fs::read(&manifest).expect("read the installed package");
        let target = dunce::canonicalize(&manifest).expect("resolve the installed package");

        prune_outside_the_workspace(root.path(), &npmrc_info);

        assert_eq!(
            fs::read(&manifest).expect("the dependency link must remain valid"),
            installed,
            "{modules_dir}",
        );
        assert!(target.is_file(), "{modules_dir}: the global virtual store package must survive");
    }
}

#[test]
fn store_prune_keeps_global_virtual_store_packages_of_a_workspace_package_with_a_hidden_cli_only_modules_dir()
 {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(workspace.join("package.json"), "{}").expect("write the root manifest");
    append_workspace_yaml(&workspace, "packages: [project]\n");
    let project = workspace.join("project");
    fs::create_dir_all(&project).expect("create workspace package");
    write_manifest(&project);
    enable_gvs_in_workspace_yaml(&workspace, "");
    pnpm_at(&workspace)
        .with_args(["install", "--modules-dir=.deps", "--reporter=silent"])
        .assert()
        .success();
    let manifest = project.join(".deps/is-positive/package.json");
    let installed = fs::read(&manifest).expect("read the installed package");

    prune_outside_the_workspace(root.path(), &npmrc_info);

    assert_eq!(fs::read(&manifest).expect("the dependency link must remain valid"), installed);
}

#[test]
fn store_prune_keeps_global_virtual_store_packages_of_a_pnp_project_without_symlinks() {
    for extra_yaml in ["lockfileDir: lock\n", ""] {
        let CommandTempCwd {
            root: _root, workspace, npmrc_info, ..
        } = CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry {
            mock_instance: _mock_instance,
            store_dir,
            ..
        } = npmrc_info;
        write_manifest(&workspace);
        enable_gvs_in_workspace_yaml(
            &workspace,
            &format!("nodeLinker: pnp\nsymlink: false\n{extra_yaml}"),
        );
        pnpm_at(&workspace)
            .with_args(["install", "--reporter=silent"])
            .assert()
            .success();
        let links = StoreDir::from(store_dir).links();
        let slots =
            || fs::read_dir(links.join("@/is-positive/1.0.0")).map(Iterator::count).unwrap_or(0);
        assert_eq!(slots(), 1, "{extra_yaml:?}: the install must use the global virtual store");

        prune(&workspace);

        assert_eq!(
            slots(),
            1,
            "{extra_yaml:?}: the PnP project's global virtual store package must survive",
        );
    }
}

#[test]
fn store_prune_keeps_global_virtual_store_packages_of_a_workspace_package_under_a_hidden_dir() {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance: _mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), "{}").expect("write the root manifest");
    append_workspace_yaml(&workspace, "packages: ['.packages/*']\n");
    let project = workspace.join(".packages/app");
    fs::create_dir_all(&project).expect("create workspace package");
    write_manifest(&project);
    enable_gvs_in_workspace_yaml(&workspace, "");
    pnpm_at(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    let manifest = project.join("node_modules/is-positive/package.json");
    let installed = fs::read(&manifest).expect("read the installed package");

    prune(&workspace);

    assert_eq!(fs::read(&manifest).expect("the dependency link must remain valid"), installed);
}

#[test]
fn store_prune_keeps_global_virtual_store_slots_from_package_configs_modules_dir() {
    assert_prune_keeps_global_virtual_store_slots(|workspace| {
        move_dependencies_to_a_project_with_its_own_lockfile(
            workspace,
            "packageConfigs:\n  project:\n    modulesDir: project_modules\n",
        );
        workspace.join("project/project_modules")
    });
}

#[test]
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "`${VAR:-default}` is a workspace YAML placeholder"
)]
fn store_prune_keeps_global_virtual_store_slots_from_a_workspace_package_modules_dir() {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        mock_instance: _mock_instance,
        store_dir,
        ..
    } = npmrc_info;
    write_manifest(&workspace);
    append_workspace_yaml(
        &workspace,
        "packages: [project]\nmodulesDir: ${PRUNE_TEST_MODULES_DIR:-vendor}\n",
    );
    let project = workspace.join("project");
    fs::create_dir_all(&project).expect("create workspace package");
    fs::write(project.join("package.json"), serde_json::json!({"name": "project"}).to_string())
        .expect("write workspace package manifest");
    enable_gvs_in_workspace_yaml(&workspace, "");
    pnpm_at(&workspace)
        .with_args(["install", "--reporter=silent"])
        .without_env("PRUNE_TEST_MODULES_DIR")
        .assert()
        .success();
    let store = StoreDir::new(store_dir);
    let live_slot =
        add_global_virtual_store_prune_anchor(&workspace, &store, &project.join("vendor"));

    prune(&workspace);

    assert!(
        live_slot.is_dir(),
        "prune must keep the slot linked from a workspace package's configured modules dir",
    );
}

fn assert_prune_keeps_global_virtual_store_slots(configure: impl FnOnce(&Path) -> PathBuf) {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        mock_instance: _mock_instance,
        store_dir,
        ..
    } = npmrc_info;
    write_manifest(&workspace);
    let modules_dir = configure(&workspace);
    enable_gvs_in_workspace_yaml(&workspace, "");
    pnpm_at(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    let store = StoreDir::new(store_dir);
    let live_slot = add_global_virtual_store_prune_anchor(&workspace, &store, &modules_dir);
    prune(&workspace);

    assert!(live_slot.is_dir(), "prune must keep the slot linked from the configured modules dir");
}

fn add_global_virtual_store_prune_anchor(
    workspace: &Path,
    store: &StoreDir,
    modules_dir: &Path,
) -> PathBuf {
    let links = store.links();
    let anchor_package = links.join("@/anchor/1.0.0/hash/node_modules/anchor");
    let custom_package = links.join("@/custom/1.0.0/hash/node_modules/custom");
    fs::create_dir_all(&anchor_package).expect("create the anchor package");
    fs::create_dir_all(&custom_package).expect("create the custom package");
    let project_modules = workspace.join("node_modules");
    fs::create_dir_all(&project_modules).expect("create the default modules directory");
    pnpm_fs::symlink_dir(&anchor_package, &project_modules.join("anchor"))
        .expect("link the anchor package from the default modules directory");
    fs::create_dir_all(modules_dir).expect("create the configured modules directory");
    pnpm_fs::symlink_dir(&custom_package, &modules_dir.join("custom"))
        .expect("link the custom package from the configured modules directory");
    links.join("@/custom/1.0.0/hash")
}

fn assert_prune_keeps_every_package_installed_by_copy(
    configure: impl FnOnce(&Path),
    installed_lockfile: &str,
) {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        mock_instance: _mock_instance,
        store_dir,
        ..
    } = npmrc_info;
    write_manifest(&workspace);
    append_workspace_yaml(&workspace, "packageImportMethod: copy\n");
    configure(&workspace);
    pnpm_at(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    assert!(
        workspace.join(installed_lockfile).is_file(),
        "the install must write {installed_lockfile}",
    );

    let store_dir = StoreDir::new(store_dir);
    let keys_before = sorted_index_keys(&store_dir);
    assert!(keys_before.len() > 1, "the install must index every package it fetched");
    let blob_paths = blob_paths_of_rows(&store_dir, &keys_before);

    prune(&workspace);

    assert_eq!(sorted_index_keys(&store_dir), keys_before);
    let missing: Vec<_> = blob_paths
        .iter()
        .filter(|path| !path.exists())
        .collect();
    assert_eq!(missing, Vec::<&PathBuf>::new(), "store prune removed files the project uses");
}

/// The install keys a runtime row by its synthesized manifest as well as
/// its integrity, and the resolution lists one archive per platform.
#[test]
fn store_prune_keeps_a_runtime_installed_by_copy() {
    let root = tempfile::tempdir().expect("create a temp dir");
    let workspace = prepare_workspace(&root, "packageImportMethod: copy\n");
    let mut server = mockito::Server::new();
    let fixtures = [runtime_fixture(&mut server, "node", "22.0.0", host_platform(), host_arch())];
    write_runtime_manifest(&workspace, &fixtures);
    write_runtime_lockfile(&workspace, &fixtures);
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile", "--reporter=silent"])
        .assert()
        .success();

    let store_dir = StoreDir::new(root.path().join("store"));
    let keys_before = sorted_index_keys(&store_dir);
    let runtime_keys: Vec<String> = keys_before
        .iter()
        .filter(|key| key.ends_with("\tnode@runtime:22.0.0"))
        .cloned()
        .collect();
    let blob_paths = blob_paths_of_rows(&store_dir, &runtime_keys);
    assert!(!blob_paths.is_empty(), "the install must index the runtime");

    prune(&workspace);

    assert_eq!(sorted_index_keys(&store_dir), keys_before);
    let missing: Vec<_> = blob_paths
        .iter()
        .filter(|path| !path.exists())
        .collect();
    assert_eq!(missing, Vec::<&PathBuf>::new(), "store prune removed the runtime's files");
}

/// An earlier pnpm keyed a runtime row by its manifest and its integrity
/// only. A project it installed still uses that row.
#[test]
fn store_prune_keeps_a_runtime_an_earlier_pnpm_installed_by_copy() {
    let root = tempfile::tempdir().expect("create a temp dir");
    let workspace = prepare_workspace(&root, "packageImportMethod: copy\n");
    let mut server = mockito::Server::new();
    let fixtures = [runtime_fixture(&mut server, "node", "22.0.0", host_platform(), host_arch())];
    write_runtime_manifest(&workspace, &fixtures);
    write_runtime_lockfile(&workspace, &fixtures);
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile", "--reporter=silent"])
        .assert()
        .success();

    let store_dir = StoreDir::new(root.path().join("store"));
    let key = sorted_index_keys(&store_dir)
        .into_iter()
        .filter(|key| key.starts_with("package-manifest\t"))
        .find(|key| key.ends_with("\tnode@runtime:22.0.0"))
        .expect("the install must index the runtime");
    let (_, after_layout) = key
        .split_once('\t')
        .and_then(|(_, rest)| rest.split_once('\t'))
        .expect("the key names the layout after its namespace");
    let earlier_key = format!("package-manifest\t{after_layout}");
    let mut index = StoreIndex::open_in(&store_dir).expect("open the store index");
    let row = index
        .get(&key)
        .expect("read the store index row")
        .expect("the row is present");
    index.set(&earlier_key, &row).expect("write the row under the earlier key");
    index
        .delete_many(std::slice::from_ref(&key))
        .expect("remove the row under the current key");
    drop(index);
    let blob_paths = blob_paths_of_rows(&store_dir, std::slice::from_ref(&earlier_key));

    prune(&workspace);

    assert!(sorted_index_keys(&store_dir).contains(&earlier_key));
    let missing: Vec<_> = blob_paths
        .iter()
        .filter(|path| !path.exists())
        .collect();
    assert_eq!(missing, Vec::<&PathBuf>::new(), "store prune removed the runtime's files");
}

/// A lockfile written by a pnpm that uses another lockfile format, such as
/// pnpm 8.
const LOCKFILE_V6: &str = "lockfileVersion: '6.0'

dependencies:
  is-positive:
    specifier: 1.0.0
    version: 1.0.0

packages:

  /is-positive@1.0.0:
    resolution: {integrity: sha512-xxzPGZ4P2uN6rROUa5N9Z7zTX6ERuE0hs6GUOc/cKBLF2NqKc16UwqHMt3tFg4CO6EBTE5UecUasg+3jZx3Ckg==}
    dev: false
";

#[test]
fn store_prune_skips_an_installed_lockfile_of_an_unsupported_version_with_a_warning() {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance: _mock_instance, .. } = npmrc_info;
    write_manifest(&workspace);
    append_workspace_yaml(&workspace, "packageImportMethod: copy\n");
    pnpm_at(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    fs::write(workspace.join("node_modules/.pnpm/lock.yaml"), LOCKFILE_V6)
        .expect("write the old lockfile");

    let output = pnpm_at(&workspace)
        .with_args(["store", "prune"])
        .output()
        .expect("run store prune");

    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDERR:\n{stderr}\n");
    assert!(output.status.success(), "store prune failed: {stderr}");
    let expected = format!(
        "Skipped {} because it was installed with lockfileVersion 6.0, \
         which this version of pnpm does not support",
        dunce::canonicalize(&workspace).expect("canonicalize the workspace").display(),
    );
    let warnings: Vec<_> = stderr
        .lines()
        .filter(|line| line.contains("lockfileVersion"))
        .collect();
    assert_eq!(warnings, [expected.as_str()]);
}

#[test]
fn store_prune_fails_on_a_broken_installed_lockfile_and_removes_nothing() {
    assert_prune_fails_on_a_broken_file_and_removes_nothing(
        "node_modules/.pnpm/lock.yaml",
        "packages: [",
    );
}

#[test]
fn store_prune_fails_on_a_broken_modules_manifest_and_removes_nothing() {
    assert_prune_fails_on_a_broken_file_and_removes_nothing("node_modules/.modules.yaml", "{");
}

fn assert_prune_fails_on_a_broken_file_and_removes_nothing(file: &str, content: &str) {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        mock_instance: _mock_instance,
        store_dir,
        ..
    } = npmrc_info;
    write_manifest(&workspace);
    append_workspace_yaml(&workspace, "packageImportMethod: copy\n");
    pnpm_at(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    fs::write(workspace.join(file), content).expect("break the file");
    let store_dir = StoreDir::new(store_dir);
    let keys_before = sorted_index_keys(&store_dir);

    let output = pnpm_at(&workspace)
        .with_args(["store", "prune"])
        .output()
        .expect("run store prune");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "store prune must fail: {stderr}");
    assert!(stderr.contains("ERR_PNPM_STORE_DIR_PRUNE_IN_USE_FILES"), "stderr={stderr}");
    assert_eq!(sorted_index_keys(&store_dir), keys_before);
}

#[test]
fn store_prune_fails_on_an_undecodable_row_of_an_installed_package_and_removes_nothing() {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        mock_instance: _mock_instance,
        store_dir,
        ..
    } = npmrc_info;
    write_manifest(&workspace);
    append_workspace_yaml(&workspace, "packageImportMethod: copy\n");
    pnpm_at(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    let store_dir = StoreDir::new(store_dir);
    let keys_before = sorted_index_keys(&store_dir);
    let blob_paths = blob_paths_of_rows(&store_dir, &keys_before);
    Command::new("node")
        .with_args([
            "-e",
            r"
            const { DatabaseSync } = require('node:sqlite');
            const db = new DatabaseSync(process.argv[1]);
            db.prepare(`UPDATE package_index SET data = ? WHERE key LIKE '%' || char(9) || 'is-positive@1.0.0'`)
              .run(Buffer.from([0xc1]));
            db.close();
            ",
        ])
        .with_arg(store_dir.root().join("index.db"))
        .assert()
        .success();

    let output = pnpm_at(&workspace)
        .with_args(["store", "prune"])
        .output()
        .expect("run store prune");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "store prune must fail: {stderr}");
    assert!(stderr.contains("ERR_PNPM_STORE_DIR_PRUNE_IN_USE_FILES"), "stderr={stderr}");
    assert_eq!(sorted_index_keys(&store_dir), keys_before);
    let missing: Vec<_> = blob_paths
        .iter()
        .filter(|path| !path.exists())
        .collect();
    assert_eq!(missing, Vec::<&PathBuf>::new(), "store prune removed files the project uses");
}

#[test]
fn store_prune_names_the_project_whose_workspace_manifest_it_cannot_read() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    write_manifest(&workspace);
    append_workspace_yaml(&workspace, "packageImportMethod: copy\n");
    pnpm_at(&workspace)
        .with_args(["install", "--reporter=silent"])
        .assert()
        .success();
    append_workspace_yaml(&workspace, "include:\n  '@example/settings':\n    - not.a.setting\n");
    let store_dir = StoreDir::new(&npmrc_info.store_dir);
    let keys_before = sorted_index_keys(&store_dir);

    let output = pnpm_at(root.path())
        .with_env("PNPM_CONFIG_STORE_DIR", &npmrc_info.store_dir)
        .with_env("PNPM_CONFIG_CACHE_DIR", &npmrc_info.cache_dir)
        .with_args(["store", "prune"])
        .output()
        .expect("run store prune");

    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDERR:\n{stderr}\n");
    assert!(!output.status.success(), "store prune must fail: {stderr}");
    assert!(stderr.contains("ERR_PNPM_STORE_DIR_PRUNE_IN_USE_FILES"), "stderr={stderr}");
    let project = dunce::canonicalize(&workspace).expect("canonicalize the workspace");
    assert!(stderr.contains(&project.display().to_string()), "stderr={stderr}");
    assert!(stderr.contains("upgrade pnpm"), "stderr={stderr}");
    assert_eq!(sorted_index_keys(&store_dir), keys_before);
}
