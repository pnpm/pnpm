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
            "require('node:fs').writeFileSync('payload.txt', process.env.BUILD_STAMP)",
        ),
        ("package/payload.txt", ORIGINAL),
    ]);
    fs::write(root.join("writer.tgz"), tarball).unwrap();
}

fn set_build_permission(project: &Path, allowed: bool) {
    fs::write(project.join("pnpm-workspace.yaml"), format!(
        "storeDir: ../store\nvirtualStoreType: project\npackageImportMethod: hardlink\nsideEffectsCache: false\nallowBuilds:\n  'writer@file:../writer.tgz': {allowed}\n"
    )).unwrap();
}

fn install(root: &Path, name: &str, allowed: bool, group: &str) -> PathBuf {
    let project = root.join(name);
    fs::create_dir(&project).unwrap();
    fs::write(
        project.join("package.json"),
        serde_json::json!({(group): {"writer":"file:../writer.tgz"}}).to_string(),
    )
    .unwrap();
    set_build_permission(&project, allowed);
    pacquet(&project)
        .with_arg("install")
        .with_env("BUILD_STAMP", name)
        .assert()
        .success();
    project
}

#[test]
fn script_writes_are_private_on_install_and_after_a_denied_build_is_enabled() {
    let root = tempfile::tempdir().unwrap();
    write_fixture(root.path());
    let sibling = install(root.path(), "denied", false, "dependencies").join(PAYLOAD);
    let rebuilt = install(root.path(), "rebuilt", false, "dependencies");
    let store = pnpm_store_dir::StoreDir::new(root.path().join("store"))
        .cas_file_path(Sha512::digest(ORIGINAL), false);
    assert!(same_file::is_same_file(rebuilt.join(PAYLOAD), &store).unwrap());
    assert!(same_file::is_same_file(&sibling, &store).unwrap());

    let fresh = install(root.path(), "fresh", true, "dependencies").join(PAYLOAD);
    assert_eq!(fs::read_to_string(&fresh).unwrap(), "fresh");
    assert_eq!(fs::read_to_string(&sibling).unwrap(), ORIGINAL);
    assert_eq!(fs::read_to_string(&store).unwrap(), ORIGINAL);

    set_build_permission(&rebuilt, true);
    pacquet(&rebuilt)
        .with_args(["rebuild", "writer"])
        .with_env("BUILD_STAMP", "rebuilt")
        .assert()
        .success();
    assert_eq!(fs::read_to_string(rebuilt.join(PAYLOAD)).unwrap(), "rebuilt");
    assert_eq!(fs::read_to_string(&fresh).unwrap(), "fresh");
    assert_eq!(fs::read_to_string(&sibling).unwrap(), ORIGINAL);
    assert_eq!(fs::read_to_string(store).unwrap(), ORIGINAL);
}

#[cfg(unix)]
#[test]
fn detachment_failure_skips_only_optional_packages() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    write_fixture(root.path());
    let unreadable = root.path().join("unreadable");
    fs::write(&unreadable, "unreadable shared file").unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&unreadable).is_ok() {
        return; // Privileged processes can read mode-000 files.
    }
    for group in ["optionalDependencies", "dependencies"] {
        let project = install(root.path(), group, false, group);
        let package = project.join("node_modules/writer");
        fs::hard_link(&unreadable, package.join("unreadable")).unwrap();
        set_build_permission(&project, true);
        let output = pacquet(&project)
            .with_args(["rebuild", "writer", "--reporter=ndjson"])
            .with_env("BUILD_STAMP", "must not run")
            .output()
            .unwrap();
        let logs = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(logs.contains("Failed to detach shared files"), "{logs}");
        if group == "optionalDependencies" {
            assert!(output.status.success(), "{logs}");
            assert!(logs.contains("pnpm:skipped-optional-dependency"), "{logs}");
            assert!(
                fs::symlink_metadata(package)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            );
        } else {
            assert!(!output.status.success(), "{logs}");
            assert_eq!(fs::read_to_string(project.join(PAYLOAD)).unwrap(), ORIGINAL);
        }
    }
}
