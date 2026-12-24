use super::pacquet;
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use sha2::{
    Digest,
    Sha512,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};

const ORIGINAL: &str = "pristine package payload";
const PAYLOAD: &str = "node_modules/writer/payload.txt";

fn write_fixture(root: &Path) {
    let tarball = crate::_utils::gzipped_tarball(&[
        (
            "package/package.json",
            r#"{"name":"writer","version":"1.0.0","scripts":{"postinstall":"node build.cjs"}}"#,
        ),
        (
            "package/build.cjs",
            r"const fs = require('node:fs')
if (!fs.existsSync('alias.txt')) fs.linkSync('payload.txt', 'alias.txt')
fs.writeFileSync('payload.txt', process.env.BUILD_STAMP)",
        ),
        ("package/payload.txt", ORIGINAL),
        ("package/duplicate.txt", ORIGINAL),
    ]);
    fs::write(root.join("writer.tgz"), tarball).unwrap();
}

#[derive(Clone, Copy)]
enum BuildPermission {
    Allowed,
    Denied,
    Undecided,
}

fn set_build_permission(project: &Path, permission: BuildPermission) {
    let policy = match permission {
        BuildPermission::Allowed => "allowBuilds:\n  'writer@file:../writer.tgz': true\n",
        BuildPermission::Denied => "allowBuilds:\n  'writer@file:../writer.tgz': false\n",
        BuildPermission::Undecided => "strictDepBuilds: false\n",
    };
    fs::write(project.join("pnpm-workspace.yaml"), format!(
        "storeDir: ../store\nvirtualStoreType: project\npackageImportMethod: hardlink\nsideEffectsCache: false\n{policy}",
    )).unwrap();
}

fn install(root: &Path, name: &str, permission: BuildPermission, group: &str) -> PathBuf {
    let project = root.join(name);
    fs::create_dir(&project).unwrap();
    fs::write(
        project.join("package.json"),
        serde_json::json!({(group): {"writer":"file:../writer.tgz"}}).to_string(),
    )
    .unwrap();
    set_build_permission(&project, permission);
    pacquet(&project)
        .with_arg("install")
        .with_env("BUILD_STAMP", name)
        .assert()
        .success();
    project
}

#[test]
fn script_writes_are_private_on_install_and_after_a_denied_build_is_enabled() {
    assert_script_writes_are_private(BuildPermission::Denied);
}

#[test]
fn script_writes_are_private_on_install_and_after_an_undecided_build_is_enabled() {
    assert_script_writes_are_private(BuildPermission::Undecided);
}

fn assert_script_writes_are_private(unapproved: BuildPermission) {
    let root = tempfile::tempdir().unwrap();
    write_fixture(root.path());
    let sibling = install(root.path(), "sibling", unapproved, "dependencies").join(PAYLOAD);
    let rebuilt = install(root.path(), "rebuilt", unapproved, "dependencies");
    let store = pnpm_store_dir::StoreDir::new(root.path().join("store"))
        .cas_file_path(Sha512::digest(ORIGINAL), false);
    assert!(same_file::is_same_file(rebuilt.join(PAYLOAD), &store).unwrap());
    assert!(same_file::is_same_file(&sibling, &store).unwrap());

    let fresh =
        install(root.path(), "fresh", BuildPermission::Allowed, "dependencies").join(PAYLOAD);
    assert_eq!(fs::read_to_string(&fresh).unwrap(), "fresh");
    assert_eq!(fs::read_to_string(&sibling).unwrap(), ORIGINAL);
    assert_eq!(fs::read_to_string(&store).unwrap(), ORIGINAL);

    set_build_permission(&rebuilt, BuildPermission::Allowed);
    pacquet(&rebuilt)
        .with_args(["rebuild", "writer"])
        .with_env("BUILD_STAMP", "rebuilt")
        .assert()
        .success();
    assert_eq!(fs::read_to_string(rebuilt.join(PAYLOAD)).unwrap(), "rebuilt");
    assert_eq!(fs::read_to_string(&fresh).unwrap(), "fresh");
    assert_eq!(fs::read_to_string(&sibling).unwrap(), ORIGINAL);
    let duplicate = rebuilt.join("node_modules/writer/duplicate.txt");
    assert_eq!(fs::read_to_string(&duplicate).unwrap(), ORIGINAL);
    assert!(!same_file::is_same_file(duplicate, &store).unwrap());
    assert_eq!(fs::read_to_string(store).unwrap(), ORIGINAL);
}

#[test]
fn rebuild_keeps_hard_links_created_by_the_package() {
    let root = tempfile::tempdir().unwrap();
    write_fixture(root.path());
    let project = install(root.path(), "first", BuildPermission::Allowed, "dependencies");
    pacquet(&project)
        .with_args(["rebuild", "writer"])
        .with_env("BUILD_STAMP", "second")
        .assert()
        .success();
    let package = project.join("node_modules/writer");
    assert_eq!(fs::read_to_string(package.join("alias.txt")).unwrap(), "second");
    assert_eq!(fs::read_to_string(package.join("duplicate.txt")).unwrap(), ORIGINAL);
}

fn link_outside_file(root: &Path, project: &Path, name: &str) -> (PathBuf, PathBuf) {
    let outside = root.join(format!("{}-{name}", project.file_name().unwrap().display()));
    fs::write(&outside, ORIGINAL).unwrap();
    let inside = project.join("node_modules/writer").join(name);
    fs::hard_link(&outside, &inside).unwrap();
    (outside, inside)
}

fn rebuild(project: &Path) {
    pacquet(project)
        .with_args(["rebuild", "writer"])
        .with_env("BUILD_STAMP", "rebuilt")
        .assert()
        .success();
}

#[test]
fn build_detaches_files_only_in_slots_imported_with_a_denied_build() {
    let root = tempfile::tempdir().unwrap();
    write_fixture(root.path());

    let allowed = install(root.path(), "allowed", BuildPermission::Allowed, "dependencies");
    let (outside, inside) = link_outside_file(root.path(), &allowed, "linked.txt");
    rebuild(&allowed);
    assert!(same_file::is_same_file(&outside, &inside).unwrap());

    let denied = install(root.path(), "denied", BuildPermission::Denied, "dependencies");
    set_build_permission(&denied, BuildPermission::Allowed);
    let (outside, inside) = link_outside_file(root.path(), &denied, "linked.txt");
    rebuild(&denied);
    assert!(!same_file::is_same_file(&outside, &inside).unwrap());
    let (outside, inside) = link_outside_file(root.path(), &denied, "linked-later.txt");
    rebuild(&denied);
    assert!(!same_file::is_same_file(&outside, &inside).unwrap());
}

#[test]
fn rebuild_detaches_files_restored_from_the_side_effects_cache() {
    let root = tempfile::tempdir().unwrap();
    write_fixture(root.path());
    for name in ["seed", "restored"] {
        let project = root.path().join(name);
        fs::create_dir(&project).unwrap();
        fs::write(
            project.join("package.json"),
            serde_json::json!({"dependencies": {"writer":"file:../writer.tgz"}}).to_string(),
        )
        .unwrap();
        fs::write(
            project.join("pnpm-workspace.yaml"),
            "storeDir: ../store\nvirtualStoreType: project\npackageImportMethod: hardlink\nsideEffectsCache: true\nallowBuilds:\n  'writer@file:../writer.tgz': true\n",
        )
        .unwrap();
        pacquet(&project)
            .with_arg("install")
            .with_env("BUILD_STAMP", "seed")
            .assert()
            .success();
    }
    let restored = root.path().join("restored");
    let cached = pnpm_store_dir::StoreDir::new(root.path().join("store"))
        .cas_file_path(Sha512::digest("seed"), false);
    assert!(same_file::is_same_file(restored.join(PAYLOAD), &cached).unwrap());

    rebuild(&restored);
    assert_eq!(fs::read_to_string(restored.join(PAYLOAD)).unwrap(), "rebuilt");
    assert_eq!(fs::read_to_string(cached).unwrap(), "seed");
}

#[cfg_attr(not(unix), ignore = "requires Unix resource limits")]
#[test]
fn detachment_failure_skips_only_optional_packages() {
    let root = tempfile::tempdir().unwrap();
    write_fixture(root.path());
    let large_file = root.path().join("large-file");
    const MAX_FILE_SIZE: u64 = 8 * 1024 * 1024;
    fs::File::create(&large_file)
        .unwrap()
        .set_len(MAX_FILE_SIZE + 1)
        .unwrap();
    for group in ["optionalDependencies", "dependencies"] {
        let project = install(root.path(), group, BuildPermission::Denied, group);
        let package = project.join("node_modules/writer");
        fs::hard_link(&large_file, package.join("large-file")).unwrap();
        set_build_permission(&project, BuildPermission::Allowed);
        let output = std::process::Command::new("python3")
            .with_current_dir(&project)
            .with_arg("-c")
            .with_arg(
                r"import os, resource, signal, sys
limit = int(sys.argv[1])
signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit))
os.execv(sys.argv[2], sys.argv[2:])",
            )
            .with_arg(MAX_FILE_SIZE.to_string())
            .with_arg(pacquet(&project).get_program())
            .with_args(["rebuild", "writer", "--reporter=ndjson"])
            .with_env("BUILD_STAMP", "must not run")
            .output()
            .unwrap();
        let logs = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(logs.contains("Failed to detach shared files"), "{logs}");
        if group == "optionalDependencies" {
            assert!(output.status.success(), "{logs}");
            assert!(logs.contains("pnpm:skipped-optional-dependency"), "{logs}");
            assert!(
                fs::symlink_metadata(package)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
            );
        } else {
            assert!(!output.status.success(), "{logs}");
            assert_eq!(fs::read_to_string(project.join(PAYLOAD)).unwrap(), ORIGINAL);
        }
    }
}
