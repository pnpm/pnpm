//! pnpm/pnpm#3807: files materialized into `node_modules` follow the
//! umask of the install that writes them, not the one that populated the
//! store. A store entry written under `022` keeps its `0644`/`0755`
//! modes, so an install under `077` has to copy rather than link it.

#![cfg(unix)]

use crate::_utils::{
    ManifestDeps,
    write_project_manifest,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_fs::file_mode::Umask;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
};
use pnpm_workspace_state::WORKSPACE_STATE_FILENAME;
use std::{
    fs,
    os::unix::{
        fs::PermissionsExt,
        process::ExitStatusExt,
    },
    path::{
        Path,
        PathBuf,
    },
    process::Command,
};

/// Ships a shell script, so the store keeps it as an `-exec` entry.
const EXEC_DEP: (&str, &str) = ("@pnpm.e2e/sh-hello-world", "1.0.1");
const EXEC_FILE_REL: &str = concat!(
    "node_modules/.pnpm/@pnpm.e2e+sh-hello-world@1.0.1/",
    "node_modules/@pnpm.e2e/sh-hello-world/sh-hello-world.sh",
);
/// Ships a plain `package.json`, which the store keeps without the
/// `-exec` suffix.
const PLAIN_DEP: (&str, &str) = ("@pnpm.e2e/bravo-dep", "1.0.0");
const PLAIN_FILE_REL: &str = concat!(
    "node_modules/.pnpm/@pnpm.e2e+bravo-dep@1.0.0/",
    "node_modules/@pnpm.e2e/bravo-dep/package.json",
);

fn pnpm_with_umask(dir: &Path, umask: Umask, args: &[&str]) {
    let pnpm = Command::cargo_bin("pnpm").expect("find the pnpm binary");
    let mask = umask.mask();
    // Set the mask before exec without a `pre_exec` hook.
    let mut command = Command::new("/bin/sh")
        .with_current_dir(dir)
        .without_ambient_pnpm_config()
        .with_arg("-c")
        .with_arg(r#"umask "$1" || exit; shift; exec "$@""#)
        .with_arg("sh")
        .with_arg(format!("{mask:o}"))
        .with_arg(pnpm.get_program())
        .with_args(args);
    let output = command.output().expect("run pnpm");
    assert!(
        output.status.success(),
        "{args:?} under umask {mask:#o} failed: {} (signal: {:?})\nstdout:\n{}\nstderr:\n{}",
        output.status,
        output.status.signal(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

fn file_mode(path: &Path) -> u32 {
    fs::metadata(path)
        .unwrap_or_else(|error| panic!("stat {}: {error}", path.display()))
        .permissions()
        .mode()
        & 0o777
}

#[test]
fn installs_materialize_files_at_the_current_umask_even_from_a_stale_store() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        store_dir, cache_dir, mock_instance, ..
    } = npmrc_info;
    let deps = ManifestDeps { prod: &[EXEC_DEP, PLAIN_DEP], ..ManifestDeps::default() };
    write_project_manifest(&workspace, "root-a", deps);

    let other = root.path().join("other-project");
    fs::create_dir(&other).expect("create the second project directory");
    fs::write(
        other.join(".npmrc"),
        format!(
            "registry={}\nstore-dir={}\ncache-dir={}\n",
            mock_instance.url(),
            store_dir.display(),
            cache_dir.display(),
        ),
    )
    .expect("write the second project's .npmrc");
    fs::write(
        other.join("pnpm-workspace.yaml"),
        format!(
            "storeDir: {}\ncacheDir: {}\nvirtualStoreType: project\n",
            store_dir.display(),
            cache_dir.display(),
        ),
    )
    .expect("write the second project's pnpm-workspace.yaml");
    write_project_manifest(&other, "root-b", deps);

    // On APFS `auto` clones before it hardlinks, so the control project
    // pins the method that the inode assertion below can then check.
    pnpm_with_umask(
        &workspace,
        Umask::from_mask(0o022),
        &["install", "--package-import-method=hardlink"],
    );
    pnpm_with_umask(&other, Umask::from_mask(0o077), &["install"]);

    assert_eq!(
        file_mode(&workspace.join(EXEC_FILE_REL)),
        0o755,
        "the store link matches the umask that wrote the store",
    );
    assert_eq!(
        file_mode(&workspace.join(PLAIN_FILE_REL)),
        0o644,
        "the store link matches the umask that wrote the store",
    );
    assert_eq!(
        file_mode(&workspace.join("node_modules").join(WORKSPACE_STATE_FILENAME)),
        0o644,
        "the workspace state file follows the install's umask",
    );
    assert_eq!(
        file_mode(&other.join("node_modules").join(WORKSPACE_STATE_FILENAME)),
        0o600,
        "the workspace state file follows the install's umask",
    );

    use std::os::unix::fs::MetadataExt;
    let inode = |path: &Path| fs::metadata(path).expect("stat").ino();

    let files_dir = store_dir.join(pnpm_store_dir::STORE_VERSION).join("files");
    let store_execs: Vec<PathBuf> = walkdir::WalkDir::new(&files_dir)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_type().is_file()
                && entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with("-exec")
        })
        .map(walkdir::DirEntry::into_path)
        .collect();
    assert_eq!(store_execs.len(), 1, "only sh-hello-world ships an exec file");
    assert_eq!(file_mode(&store_execs[0]), 0o755, "the store keeps the umask that wrote it");

    let a_exec = workspace.join(EXEC_FILE_REL);
    let b_exec = other.join(EXEC_FILE_REL);
    assert_eq!(
        inode(&a_exec),
        inode(&store_execs[0]),
        "a matching-mode store file is still hardlinked",
    );
    assert_ne!(
        inode(&b_exec),
        inode(&store_execs[0]),
        "a store file written under another umask is not hardlinked into node_modules",
    );

    assert_eq!(
        file_mode(&b_exec),
        0o700,
        "linking the bin preserves the install's private executable mode",
    );
    assert_eq!(
        file_mode(&other.join(PLAIN_FILE_REL)),
        0o600,
        "a plain file from a 022-era store is copied at the current umask's entry mode",
    );

    drop(root);
}

/// A local-directory dependency is imported from its project's own files,
/// not from the store, so those files keep the modes the project gave them
/// whatever the umask.
#[test]
fn local_directory_dependency_files_keep_their_project_modes() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let local_dep = root.path().join("local-dep");
    fs::create_dir(&local_dep).expect("create the local dependency");
    fs::write(
        local_dep.join("package.json"),
        serde_json::json!({ "name": "local-dep", "version": "1.0.0" }).to_string(),
    )
    .expect("write the local dependency's package.json");
    let run = local_dep.join("run");
    fs::write(&run, "#!/bin/sh\n").expect("write the local dependency's script");
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).expect("chmod the script");

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": { "local-dep": format!("file:{}", local_dep.display()) },
        })
        .to_string(),
    )
    .expect("write package.json");

    pnpm_with_umask(&workspace, Umask::from_mask(0o077), &["install"]);

    assert_eq!(
        file_mode(&workspace.join("node_modules/local-dep/run")),
        0o755,
        "the project's executable stays executable",
    );

    drop((root, mock_instance));
}

/// pnpm/pnpm#16677: a world-writable store gives its entries the group-write
/// bit and no other-write bit, which differ from the umask `000` modes only in
/// write bits the store already grants, so they are still hardlinked.
#[test]
fn installs_hardlink_from_a_world_writable_store_under_umask_000() {
    use std::os::unix::fs::MetadataExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;
    write_project_manifest(
        &workspace,
        "root",
        ManifestDeps { prod: &[EXEC_DEP, PLAIN_DEP], ..ManifestDeps::default() },
    );
    fs::create_dir_all(&store_dir).expect("create the store directory");
    fs::set_permissions(&store_dir, fs::Permissions::from_mode(0o777))
        .expect("make the store directory world-writable");

    pnpm_with_umask(
        &workspace,
        Umask::from_mask(0o000),
        &["install", "--package-import-method=hardlink"],
    );

    let files_dir = store_dir.join(pnpm_store_dir::STORE_VERSION).join("files");
    let store_inodes: Vec<u64> = walkdir::WalkDir::new(&files_dir)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| {
            entry
                .metadata()
                .expect("stat a store entry")
                .ino()
        })
        .collect();
    for (rel, mode) in [(EXEC_FILE_REL, 0o775), (PLAIN_FILE_REL, 0o664)] {
        let installed = workspace.join(rel);
        assert_eq!(file_mode(&installed), mode, "{rel} carries the store entry's mode");
        let inode = fs::metadata(&installed).expect("stat").ino();
        assert!(store_inodes.contains(&inode), "{rel} is hardlinked from the store");
    }

    drop((root, mock_instance));
}

/// Every file pnpm writes into a project gets the mode the umask gives a new
/// file, so another user can read it. Root installing in one Docker stage and
/// a non-root user running the next is the common case.
#[test]
fn files_pnpm_writes_into_a_project_follow_the_umask() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_project_manifest(
        &workspace,
        "root",
        ManifestDeps { prod: &[PLAIN_DEP], ..ManifestDeps::default() },
    );
    for entry in walkdir::WalkDir::new(&workspace) {
        let entry = entry.expect("walk the seeded project");
        if entry.file_type().is_file() {
            fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o644))
                .expect("normalize a seeded file's mode");
        }
    }
    let edit_dir = workspace.join("node_modules/.pnpm_patches/@pnpm.e2e/bravo-dep@1.0.0");

    pnpm_with_umask(&workspace, Umask::from_mask(0o022), &["install"]);
    pnpm_with_umask(&workspace, Umask::from_mask(0o022), &["patch", "@pnpm.e2e/bravo-dep@1.0.0"]);
    fs::write(edit_dir.join("index.js"), "module.exports = 'patched'\n").expect("edit the package");
    pnpm_with_umask(
        &workspace,
        Umask::from_mask(0o022),
        &["patch-commit", edit_dir.to_str().expect("a UTF-8 edit dir")],
    );

    let owner_only: Vec<_> = walkdir::WalkDir::new(&workspace)
        .into_iter()
        .map(|entry| entry.expect("walk the project"))
        .filter(|entry| entry.file_type().is_file())
        .filter(|entry| file_mode(entry.path()) & 0o044 == 0)
        .map(|entry| {
            entry
                .path()
                .strip_prefix(&workspace)
                .unwrap()
                .to_path_buf()
        })
        .collect();
    assert!(owner_only.is_empty(), "files only their owner can read: {owner_only:?}");

    drop((root, mock_instance));
}

#[test]
fn a_private_bin_stays_hardlinked_across_installs() {
    use std::os::unix::fs::MetadataExt;

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    write_project_manifest(
        &workspace,
        "private-bin",
        ManifestDeps { prod: &[EXEC_DEP], ..ManifestDeps::default() },
    );
    let install = || {
        pnpm_with_umask(
            &workspace,
            Umask::from_mask(0o077),
            &["install", "--package-import-method=hardlink"],
        );
    };
    let bin = workspace.join(EXEC_FILE_REL);
    install();
    let first = fs::metadata(&bin).unwrap();
    assert_eq!(file_mode(&bin), 0o700);
    assert!(first.nlink() > 1);

    fs::remove_dir_all(workspace.join("node_modules")).unwrap();
    install();
    assert_eq!(file_mode(&bin), 0o700);
    assert_eq!(fs::metadata(&bin).unwrap().ino(), first.ino());
    drop((npmrc_info, root));
}
