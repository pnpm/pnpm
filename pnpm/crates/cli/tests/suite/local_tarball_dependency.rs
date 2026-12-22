//! End-to-end coverage for local `file:*.tgz` dependencies.
//!
//! A `file:` tarball's name, version, and integrity live inside the
//! archive, not in its specifier, and pacquet builds the lockfile before
//! the install pass, so the local resolver reads them during
//! resolution, for the same reason the remote-tarball resolver downloads
//! at resolve time (see `tarball_url_dependency.rs`).
//!
//! Covers <https://github.com/pnpm/pnpm/issues/13379>.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fixtures::{
        tarball_entries,
        tarball_with_manifest,
        tarball_without_manifest,
        uncompressed_tar_entries,
    },
};
use std::{
    fs,
    path::Path,
    process::Command,
};

mod peers;

fn write_tarball(workspace: &Path, file_name: &str, manifest: &serde_json::Value) {
    fs::write(workspace.join(file_name), tarball_with_manifest(manifest)).expect("write tarball");
}

#[cfg(windows)]
#[test]
fn local_tarball_with_invalid_windows_filename_installs() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("fixture.tgz"),
        tarball_entries(&[
            ("package/package.json", br#"{"name":"filename-fixture","version":"1.0.0"}"#),
            ("package/assets/icon.svg?as=metadata.d.ts", b"export default 42;"),
        ]),
    )
    .expect("write tarball");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "filename-fixture": "file:./fixture.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    let installed = workspace.join("node_modules/filename-fixture/assets/icon.svgas=metadata.d.ts");
    assert_eq!(fs::read(&installed).unwrap(), b"export default 42;");

    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_eq!(fs::read(installed).unwrap(), b"export default 42;");
    drop((root, mock_instance));
}

/// The name would otherwise prefix the package id, where its `(` pairs with
/// the `)` of the file name into a peer suffix that hides the tarball locator.
#[test]
fn local_tarball_whose_name_forges_a_registry_package_id_is_rejected() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_tarball(
        &workspace,
        "fixture).tgz",
        &serde_json::json!({
            "name": "fake-pkg(",
            "version": "1.0.0",
            "scripts": { "postinstall": r#"node -e "require('fs').writeFileSync('built', '')""# },
        }),
    );
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "fixture": "file:./fixture).tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::write(workspace.join("pnpm-workspace.yaml"), "allowBuilds:\n  fake-pkg: true\n")
        .expect("write pnpm-workspace.yaml");

    let output = pacquet
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(!output.status.success(), "the install must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(r#"has an invalid name: "fake-pkg(""#), "{stderr}");
    assert!(!workspace.join("pnpm-lock.yaml").exists(), "no lockfile may be written");
    assert!(!workspace.join("node_modules").exists(), "nothing may be installed");

    drop((root, mock_instance));
}

#[test]
fn local_tarball_dependency_is_recorded_and_installed() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_tarball(
        &workspace,
        "pkg-from-tarball-1.0.0.tgz",
        &serde_json::json!({ "name": "pkg-from-tarball", "version": "1.0.0" }),
    );
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "pkg-from-tarball": "file:./pkg-from-tarball-1.0.0.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(
        lockfile.contains("pkg-from-tarball@file:pkg-from-tarball-1.0.0.tgz:"),
        "the tarball must be keyed by <name>@file:<path> in packages: and snapshots::\n{lockfile}",
    );
    assert!(
        lockfile.contains("tarball: file:pkg-from-tarball-1.0.0.tgz"),
        "the resolution must point back at the local tarball:\n{lockfile}",
    );
    assert!(
        lockfile.contains("version: 1.0.0"),
        "the version read from the bundled manifest must be recorded:\n{lockfile}",
    );

    let installed = workspace.join(
        "node_modules/.pnpm/pkg-from-tarball@file+pkg-from-tarball-1.0.0.tgz/node_modules/pkg-from-tarball/package.json",
    );
    assert!(installed.exists(), "the tarball must be extracted into the virtual store");

    // The frozen install proves the recorded entries are complete enough
    // to install from without re-resolving.
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(installed.exists(), "a frozen install must materialize the tarball too");

    drop((root, mock_instance));
}

/// Covers <https://github.com/pnpm/pnpm/issues/19235>.
#[test]
fn uncompressed_local_tar_dependency_is_recorded_and_installed() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("local-tar-pkg.tar"),
        uncompressed_tar_entries(&[
            ("package/package.json", br#"{"name":"local-tar-pkg","version":"1.0.0"}"#),
            ("package/index.js", b"module.exports = 1;"),
        ]),
    )
    .expect("write tar");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "local-tar-pkg": "file:./local-tar-pkg.tar" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(lockfile.contains("local-tar-pkg@file:local-tar-pkg.tar:"), "{lockfile}");
    assert!(lockfile.contains("version: 1.0.0"), "{lockfile}");

    let installed = workspace.join(
        "node_modules/.pnpm/local-tar-pkg@file+local-tar-pkg.tar/node_modules/local-tar-pkg/index.js",
    );
    assert_eq!(fs::read(&installed).expect("read installed file"), b"module.exports = 1;");

    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(installed.exists(), "a frozen install must materialize the tar too");

    drop((root, mock_instance));
}

#[test]
fn frozen_install_rejects_a_changed_local_tarball_from_a_warm_store() {
    check_frozen_transitive_tarball("direct");
}

#[test]
fn frozen_install_rejects_a_changed_transitive_tarball_from_a_warm_store() {
    check_frozen_transitive_tarball("changed");
}

#[test]
fn frozen_install_rejects_a_deleted_transitive_tarball_from_a_warm_store() {
    check_frozen_transitive_tarball("deleted");
}

#[test]
fn frozen_install_rejects_a_transitive_tarball_replaced_by_a_directory() {
    check_frozen_transitive_tarball("directory");
}

#[test]
fn frozen_install_skips_deleted_tarballs_in_excluded_dev_dependencies() {
    check_frozen_transitive_tarball("excluded");
}

#[test]
fn frozen_install_skips_deleted_tarballs_in_unsupported_optional_dependencies() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let tarball = workspace.join("pkg-from-tarball-1.0.0.tgz");
    fs::write(
        &tarball,
        tarball_entries(&[
            (
                "package/package.json",
                br#"{"name":"pkg-from-tarball","version":"1.0.0","os":["nonexistent-os"]}"#,
            ),
            ("package/index.js", b"module.exports = 'first'\n"),
        ]),
    )
    .expect("write initial tarball");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "optionalDependencies": { "pkg-from-tarball": "file:./pkg-from-tarball-1.0.0.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    fs::remove_file(&tarball).expect("remove tarball");

    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    drop((root, mock_instance));
}

/// Install a project whose optional dependency is a local tarball for another
/// operating system, delete the tarball, and run a frozen install with `args`.
fn frozen_install_without_an_unsupported_optional_tarball(args: &[&str]) -> std::process::Output {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let tarball = workspace.join("pkg-from-tarball-1.0.0.tgz");
    fs::write(
        &tarball,
        tarball_entries(&[
            (
                "package/package.json",
                br#"{"name":"pkg-from-tarball","version":"1.0.0","os":["nonexistent-os"]}"#,
            ),
            ("package/index.js", b"module.exports = 'first'\n"),
        ]),
    )
    .expect("write initial tarball");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "optionalDependencies": { "pkg-from-tarball": "file:./pkg-from-tarball-1.0.0.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    fs::remove_file(&tarball).expect("remove tarball");

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(args)
        .output()
        .expect("run frozen install");
    drop((root, mock_instance));
    output
}

/// `--force` alone keeps an optional dependency for another platform
/// skipped, so its deleted tarball is not read.
#[test]
fn frozen_install_force_skips_deleted_tarballs_in_unsupported_optional_dependencies() {
    let output = frozen_install_without_an_unsupported_optional_tarball(&[
        "install",
        "--frozen-lockfile",
        "--force",
    ]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

/// `--force` under `forceIgnoresPlatform` installs an optional dependency for
/// another platform, so its deleted tarball fails the install.
#[test]
fn frozen_install_force_ignoring_platform_verifies_tarballs_in_unsupported_optional_dependencies() {
    let output = frozen_install_without_an_unsupported_optional_tarball(&[
        "install",
        "--frozen-lockfile",
        "--force",
        "--config.force-ignores-platform=true",
    ]);
    assert!(!output.status.success(), "force must verify previously skipped optional tarballs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_TARBALL_READ_LOCAL_TARBALL"), "{stderr}");
}

/// Install a project that requires a local tarball whose `engines.node` no
/// Node.js version satisfies, and run a frozen install with `args`.
fn frozen_install_of_a_required_tarball_no_node_satisfies(args: &[&str]) -> std::process::Output {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("pkg-from-tarball-1.0.0.tgz"),
        tarball_entries(&[
            (
                "package/package.json",
                br#"{"name":"pkg-from-tarball","version":"1.0.0","engines":{"node":"<1"}}"#,
            ),
            ("package/index.js", b"module.exports = 'first'\n"),
        ]),
    )
    .expect("write tarball");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "pkg-from-tarball": "file:./pkg-from-tarball-1.0.0.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(args)
        .output()
        .expect("run frozen install");
    drop((root, mock_instance));
    output
}

/// `--force` lifts `engineStrict`, so a required local tarball whose
/// `engines` the host does not satisfy does not fail a frozen install.
#[test]
fn frozen_install_force_lifts_engine_strict_for_a_required_tarball() {
    let output = frozen_install_of_a_required_tarball_no_node_satisfies(&[
        "install",
        "--frozen-lockfile",
        "--force",
        "--engine-strict",
    ]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

/// Without `--force`, `engineStrict` fails a frozen install on a required
/// local tarball whose `engines` the host does not satisfy.
#[test]
fn frozen_install_engine_strict_rejects_a_required_tarball_no_node_satisfies() {
    let output = frozen_install_of_a_required_tarball_no_node_satisfies(&[
        "install",
        "--frozen-lockfile",
        "--engine-strict",
    ]);
    assert!(!output.status.success(), "engineStrict must reject the tarball");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_UNSUPPORTED_ENGINE"), "{stderr}");
}

#[test]
fn frozen_install_skips_deleted_tarballs_in_lockfile_only_mode() {
    check_frozen_transitive_tarball("lockfile-only");
}

#[test]
fn fetch_rejects_changed_tarballs_from_lockfile_only_workspace_importers() {
    check_frozen_transitive_tarball("fetch");
}

/// `pnpm fetch` skips a local directory but not the dependencies the
/// lockfile records for it, so a tarball reached only through the
/// directory is still checked against its recorded integrity.
#[test]
fn fetch_rejects_a_changed_tarball_reached_through_a_local_directory() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let tarball = workspace.join("pkg-from-tarball-1.0.0.tgz");
    setup_transitive_workspace(&workspace, &tarball, "changed");
    let parent = workspace.join("parent");
    fs::create_dir(&parent).expect("create the local directory");
    fs::write(
        parent.join("package.json"),
        serde_json::json!({
            "name": "parent",
            "version": "1.0.0",
            "dependencies": { "pkg-from-tarball": format!("file:{}", tarball.display()) },
        })
        .to_string(),
    )
    .expect("write the local directory's manifest");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "parent": "file:./parent" } }).to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    apply_mutation(&workspace, &tarball, "changed");
    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_arg("fetch")
        .output()
        .expect("run pnpm fetch");

    assert_mutation_output(&output, "changed");
    drop((root, mock_instance));
}

/// `pnpm fetch` skips a local directory that a local tarball depends on.
/// The current lockfile it writes keeps the tarball without its edge to
/// the skipped directory, so the hoisted install that follows can read it.
#[test]
fn hoisted_install_after_fetch_skipped_a_directory_a_tarball_depends_on() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    crate::_utils::append_workspace_yaml_key(&workspace, "nodeLinker", "hoisted");
    let local = workspace.join("local");
    fs::create_dir(&local).expect("create the local directory");
    fs::write(local.join("package.json"), r#"{"name":"local","version":"1.0.0"}"#)
        .expect("write the local directory's manifest");
    write_tarball(
        &workspace,
        "parent.tgz",
        &serde_json::json!({
            "name": "parent",
            "version": "1.0.0",
            "dependencies": { "local": format!("file:{}", local.display()) },
        }),
    );
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "parent": "file:./parent.tgz" } }).to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read lockfile");
    assert!(lockfile.contains("type: directory"), "{lockfile}");

    let pnpm =
        || Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(&workspace);
    pnpm()
        .with_arg("fetch")
        .assert()
        .success();
    pnpm()
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .assert()
        .success();

    assert!(workspace.join("node_modules/local/package.json").exists());
    drop((root, mock_instance));
}

#[test]
#[cfg(unix)]
fn frozen_install_rejects_fifo_tarballs_without_hanging() {
    check_frozen_transitive_tarball("fifo");
}

fn setup_transitive_workspace(workspace: &Path, tarball: &Path, mutation: &str) {
    fs::write(
        tarball,
        tarball_entries(&[
            ("package/package.json", br#"{"name":"pkg-from-tarball","version":"1.0.0"}"#),
            ("package/index.js", b"module.exports = 'first'\n"),
        ]),
    )
    .expect("write initial tarball");
    write_tarball(
        workspace,
        "parent.tgz",
        &serde_json::json!({
            "name": "parent",
            "version": "1.0.0",
            "dependencies": { "pkg-from-tarball": format!("file:{}", tarball.display()) },
        }),
    );
    let dep_field = if mutation == "excluded" { "devDependencies" } else { "dependencies" };
    let dep_value = if mutation == "direct" {
        serde_json::json!({ "pkg-from-tarball": "file:./pkg-from-tarball-1.0.0.tgz" })
    } else {
        serde_json::json!({ "parent": "file:./parent.tgz" })
    };
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            dep_field: dep_value,
        })
        .to_string(),
    )
    .expect("write package.json");
}

fn apply_mutation(workspace: &Path, tarball: &Path, mutation: &str) {
    fs::write(
        tarball,
        tarball_entries(&[
            ("package/package.json", br#"{"name":"pkg-from-tarball","version":"1.0.0"}"#),
            ("package/index.js", b"module.exports = 'second'\n"),
        ]),
    )
    .expect("replace tarball");
    match mutation {
        "deleted" | "lockfile-only" => {
            fs::remove_file(tarball).expect("remove tarball");
        }
        "directory" => {
            fs::remove_file(tarball).expect("remove tarball");
            fs::create_dir(tarball).expect("replace tarball with directory");
        }
        "fetch" => {
            fs::write(workspace.join("package.json"), r#"{"name":"root","version":"1.0.0"}"#)
                .expect("remove manifest dependencies");
            let lockfile_path = workspace.join("pnpm-lock.yaml");
            let lockfile = fs::read_to_string(&lockfile_path).expect("read lockfile");
            fs::write(&lockfile_path, lockfile.replace("\n  .:", "\n  packages/app:"))
                .expect("retain only a lockfile workspace importer");
        }
        #[cfg(unix)]
        "fifo" => {
            fs::remove_file(tarball).expect("remove tarball");
            let status = std::process::Command::new("mkfifo")
                .with_arg(tarball)
                .status()
                .expect("run mkfifo");
            assert!(status.success(), "mkfifo failed");
        }
        _ => {}
    }
}

fn assert_mutation_output(output: &std::process::Output, mutation: &str) {
    if matches!(mutation, "excluded" | "lockfile-only") {
        assert!(
            output.status.success(),
            "excluded or lockfile-only tarballs must not be read: {output:?}",
        );
        return;
    }
    assert!(!output.status.success(), "a changed local tarball must fail a frozen install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected_error = match mutation {
        "changed" | "direct" | "fetch" => "ERR_PNPM_TARBALL_INTEGRITY",
        _ => "ERR_PNPM_TARBALL_READ_LOCAL_TARBALL",
    };
    assert!(stderr.contains(expected_error), "expected {expected_error}, got:\n{stderr}");
    if matches!(mutation, "deleted" | "directory" | "fifo") {
        assert!(
            stderr
                .split_whitespace()
                .collect::<String>()
                .contains("pkg-from-tarball-1.0.0.tgz"),
            "expected the tarball filename in the error, got:\n{stderr}",
        );
    }
}

fn check_frozen_transitive_tarball(mutation: &str) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let tarball = workspace.join("pkg-from-tarball-1.0.0.tgz");
    setup_transitive_workspace(&workspace, &tarball, mutation);

    pacquet
        .with_arg("install")
        .assert()
        .success();

    apply_mutation(&workspace, &tarball, mutation);

    let mut command =
        Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(&workspace);
    command = if mutation == "fetch" {
        command.with_arg("fetch")
    } else if mutation == "excluded" {
        command.with_args(["install", "--frozen-lockfile", "--prod"])
    } else if mutation == "lockfile-only" {
        command.with_args(["install", "--frozen-lockfile", "--lockfile-only"])
    } else {
        command.with_args(["install", "--frozen-lockfile"])
    };
    let output = command.output().expect("run frozen install");
    assert_mutation_output(&output, mutation);

    drop((root, mock_instance));
}

/// An archive with no `package.json` at all is the one tarball shape
/// with no name of its own to prefix its dep path with, so pnpm falls
/// back to the alias the consumer gave it.
///
/// Covers <https://github.com/pnpm/pnpm/issues/13410>.
#[test]
fn local_tarball_without_a_bundled_manifest_installs_under_its_alias() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(workspace.join("no-manifest-1.0.0.tgz"), tarball_without_manifest())
        .expect("write tarball");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "no-manifest": "file:./no-manifest-1.0.0.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(
        lockfile.contains("no-manifest@file:no-manifest-1.0.0.tgz:"),
        "the alias must key the tarball in packages: and snapshots::\n{lockfile}",
    );
    assert!(
        lockfile.contains("version: 0.0.0"),
        "a package with no manifest is recorded at version 0.0.0:\n{lockfile}",
    );

    let installed = workspace.join(
        "node_modules/.pnpm/no-manifest@file+no-manifest-1.0.0.tgz/node_modules/no-manifest",
    );
    assert!(installed.join("README.md").exists(), "the archive's contents must be extracted");
    let placeholder =
        fs::read_to_string(installed.join("package.json")).expect("read the placeholder manifest");
    assert!(
        placeholder.contains("_pnpmPlaceholder"),
        "an extraction with no manifest of its own gets pnpm's placeholder: {placeholder}",
    );

    drop((root, mock_instance));
}

/// A package without manifest / synthesized version must not match
/// ranged packageExtensions selectors (such as `@<2` or `@*`), but
/// bare selectors without a range can still apply.
///
/// Covers <https://github.com/pnpm/pnpm/issues/15007>.
#[test]
fn no_manifest_tarball_does_not_match_ranged_package_extensions() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(workspace.join("no-manifest-1.0.0.tgz"), tarball_without_manifest())
        .expect("write tarball");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "no-manifest": "file:./no-manifest-1.0.0.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packageExtensions:\n  'no-manifest@<2':\n    dependencies:\n      is-positive: '1.0.0'\n  'no-manifest@*':\n    dependencies:\n      is-negative: '1.0.0'\n  'no-manifest':\n    peerDependencies:\n      '@pnpm.e2e/dep-of-pkg-with-1-dep': '100.0.0'\n    peerDependenciesMeta:\n      '@pnpm.e2e/dep-of-pkg-with-1-dep':\n        optional: true\n",
    )
    .expect("write pnpm-workspace.yaml");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(
        lockfile.contains("no-manifest@file:no-manifest-1.0.0.tgz:"),
        "the alias must key the tarball in packages: and snapshots::\n{lockfile}",
    );
    assert!(
        lockfile.contains("version: 0.0.0"),
        "a package with no manifest is recorded at version 0.0.0:\n{lockfile}",
    );
    assert!(
        !lockfile.contains("is-positive"),
        "ranged selector @<2 must not match synthesized version:\n{lockfile}",
    );
    assert!(
        !lockfile.contains("is-negative"),
        "ranged selector @* must not match synthesized version:\n{lockfile}",
    );
    assert!(
        lockfile.contains("@pnpm.e2e/dep-of-pkg-with-1-dep"),
        "bare selector must match package without manifest:\n{lockfile}",
    );

    drop((root, mock_instance));
}

/// An entry at the archive root has no top-level directory to strip, so
/// it is keyed by its own name. pnpm 11 installs such an archive, and
/// rejecting it here instead fails the whole install with
/// `ERR_PNPM_TARBALL_IO_ERROR`, only after exhausting the network
/// retries.
///
/// Covers <https://github.com/pnpm/pnpm/issues/14701>.
#[test]
fn local_tarball_with_a_root_level_entry_installs() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    // macOS `bsdtar` emits the zero-length `AppleDouble` `._package` when
    // the source cannot store xattrs natively, so packing with `tar`
    // rather than `npm pack` produces this shape.
    let manifest = serde_json::json!({ "name": "pkg-root-entry", "version": "1.0.0" }).to_string();
    fs::write(
        workspace.join("pkg-root-entry-1.0.0.tgz"),
        tarball_entries(&[("._package", b""), ("package/package.json", manifest.as_bytes())]),
    )
    .expect("write tarball");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "pkg-root-entry": "file:./pkg-root-entry-1.0.0.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let installed = workspace.join(
        "node_modules/.pnpm/pkg-root-entry@file+pkg-root-entry-1.0.0.tgz/node_modules/pkg-root-entry",
    );
    assert!(
        installed.join("package.json").exists(),
        "the manifest under `package/` must still be extracted to the package root",
    );
    assert!(
        installed.join("._package").exists(),
        "the root-level entry must be extracted under its own name, as pnpm 11 does",
    );

    drop((root, mock_instance));
}

/// An archive with no wrapping directory at all keys its `package.json`
/// at the package root, so the resolve-time read finds the name and
/// version there and the dependency is recorded under them rather than
/// under the alias the consumer happened to give it. pnpm 11 records
/// `real-name@file:...` at `9.9.9` for this archive, and a lockfile the
/// two CLIs disagree about fails a `--frozen-lockfile` install.
#[test]
fn flat_local_tarball_is_recorded_under_its_bundled_name() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("flat-1.0.0.tgz"),
        tarball_entries(&[
            ("package.json", br#"{"name":"real-name","version":"9.9.9"}"#),
            ("index.js", b"module.exports = 1\n"),
            ("lib/helper.js", b"module.exports = 2\n"),
        ]),
    )
    .expect("write tarball");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "myalias": "file:./flat-1.0.0.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(
        lockfile.contains("real-name@file:flat-1.0.0.tgz:"),
        "the bundled name must key the tarball, not the alias `myalias`:\n{lockfile}",
    );
    assert!(
        lockfile.contains("version: 9.9.9"),
        "the version read from the manifest at the archive root must be recorded:\n{lockfile}",
    );

    let installed =
        workspace.join("node_modules/.pnpm/real-name@file+flat-1.0.0.tgz/node_modules/real-name");
    assert!(
        installed.join("index.js").exists(),
        "the package must be materialized under its bundled name",
    );
    // A nested entry still loses its first component, so `lib/helper.js`
    // lands at the package root and `lib/` is gone. pnpm 11 flattens the
    // same way, its `parseString` trimming through the first separator
    // whatever that separator separates.
    assert!(installed.join("helper.js").exists(), "a nested entry is flattened, as on pnpm 11");
    assert!(!installed.join("lib").exists());

    drop((root, mock_instance));
}

/// A local tarball's own dependencies are readable only from the
/// manifest bundled in the archive, so they exercise the resolve-time
/// read from a second angle: the dep path alone would not reveal them.
#[test]
fn local_tarball_dependency_pulls_in_its_own_dependencies() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_tarball(
        &workspace,
        "tarball-with-deps-1.0.0.tgz",
        &serde_json::json!({
            "name": "tarball-with-deps",
            "version": "1.0.0",
            "dependencies": { "is-positive": "1.0.0" },
        }),
    );
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "tarball-with-deps": "file:./tarball-with-deps-1.0.0.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(
        lockfile.contains("is-positive@1.0.0"),
        "the tarball's own dependency must be resolved:\n{lockfile}",
    );

    let installed = workspace.join(
        "node_modules/.pnpm/tarball-with-deps@file+tarball-with-deps-1.0.0.tgz/node_modules/is-positive/package.json",
    );
    assert!(installed.exists(), "the tarball's dependency must be linked beside it");

    drop((root, mock_instance));
}

/// The lockfile records a local tarball relative to the lockfile
/// directory, and the install collapses `.` and `..` when it joins that
/// path back on, so resolution has to read the file the collapsed path
/// names. Unix is where the two spellings can part: it walks a symlink
/// before applying `..`, while Windows collapses the path first.
#[cfg(unix)]
#[test]
fn absolute_tarball_path_crossing_a_symlink_reads_what_it_installs() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    // `<ws>/alias/../real/pkg.tgz` names `<ws>/deep/real/pkg.tgz` when the
    // filesystem walks it and `<ws>/real/pkg.tgz` when `..` is collapsed
    // lexically, so the two spellings carry different versions.
    fs::create_dir_all(workspace.join("deep/real")).expect("create deep/real");
    fs::create_dir_all(workspace.join("real")).expect("create real");
    write_tarball(
        &workspace.join("deep/real"),
        "pkg.tgz",
        &serde_json::json!({ "name": "pkg-from-tarball", "version": "1.0.0" }),
    );
    write_tarball(
        &workspace.join("real"),
        "pkg.tgz",
        &serde_json::json!({ "name": "pkg-from-tarball", "version": "2.0.0" }),
    );
    std::os::unix::fs::symlink(workspace.join("deep/real"), workspace.join("alias"))
        .expect("symlink alias -> deep/real");

    let spec = workspace.join("alias/../real/pkg.tgz");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "pkg-from-tarball": format!("file:{}", spec.display()) },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let installed =
        fs::read_to_string(workspace.join("node_modules/pkg-from-tarball/package.json"))
            .expect("read the installed manifest");
    let lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(
        installed.contains(r#""version":"2.0.0""#),
        "the installed package must be the one the recorded path names:\n{installed}\n{lockfile}",
    );

    drop((root, mock_instance));
}

#[test]
fn adding_package_succeeds_after_deleting_local_tarball_source() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let tarball_path = workspace.join("pkg-from-tarball-1.0.0.tgz");
    write_tarball(
        &workspace,
        "pkg-from-tarball-1.0.0.tgz",
        &serde_json::json!({
            "name": "pkg-from-tarball",
            "version": "1.0.0",
            "dependencies": { "is-positive": "1.0.0" },
        }),
    );
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "pkg-from-tarball": "file:./pkg-from-tarball-1.0.0.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    fs::remove_file(&tarball_path).expect("delete local tarball");
    assert!(!tarball_path.exists());

    let add_cmd = crate::_utils::pnpm_in(&workspace);
    add_cmd
        .with_args(["add", "ms"])
        .assert()
        .success();

    let installed_tarball_pkg =
        fs::read_to_string(workspace.join("node_modules/pkg-from-tarball/package.json"))
            .expect("read the installed manifest");
    assert!(installed_tarball_pkg.contains(r#""version":"1.0.0""#));
    assert!(
        workspace
            .join("node_modules/.pnpm/pkg-from-tarball@file+pkg-from-tarball-1.0.0.tgz/node_modules/is-positive/package.json")
            .exists(),
        "transitive dependency is-positive must remain installed",
    );
    assert!(workspace.join("node_modules/ms/package.json").exists());

    drop((root, mock_instance));
}

/// A tarball replaced at the same path keeps its `file:` specifier, so only
/// its bytes tell an install that the lockfile no longer describes it.
///
/// Covers <https://github.com/pnpm/pnpm/issues/2437>.
#[test]
fn install_re_resolves_a_local_tarball_replaced_at_the_same_path() {
    for args in [&["install"][..], &["install", "pkg-from-tarball"]] {
        let CommandTempCwd {
            pacquet,
            root,
            workspace,
            npmrc_info,
            ..
        } = CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;

        let tarball = workspace.join("pkg-from-tarball.tgz");
        let write_version = |version: &str, content: &str| {
            let manifest = format!(r#"{{"name":"pkg-from-tarball","version":"{version}"}}"#);
            fs::write(
                &tarball,
                tarball_entries(&[
                    ("package/package.json", manifest.as_bytes()),
                    ("package/index.js", content.as_bytes()),
                ]),
            )
            .expect("write tarball");
        };
        write_version("1.0.0", "module.exports = 'first'\n");
        fs::write(
            workspace.join("package.json"),
            serde_json::json!({
                "name": "root",
                "version": "1.0.0",
                "dependencies": { "pkg-from-tarball": "file:./pkg-from-tarball.tgz" },
            })
            .to_string(),
        )
        .expect("write package.json");

        pacquet
            .with_arg("install")
            .assert()
            .success();

        write_version("1.0.1", "module.exports = 'second'\n");

        let installed = workspace.join("node_modules/pkg-from-tarball");
        let assert_second = |context: &str| {
            let manifest = fs::read_to_string(installed.join("package.json"))
                .expect("read the installed manifest");
            assert!(manifest.contains(r#""version":"1.0.1""#), "{context}: {manifest}");
            let index =
                fs::read_to_string(installed.join("index.js")).expect("read the installed index");
            assert_eq!(index, "module.exports = 'second'\n", "{context}");
        };

        crate::_utils::pnpm_in(&workspace)
            .with_args(args)
            .assert()
            .success();
        assert_second(&format!("pnpm {}", args.join(" ")));
        let lockfile =
            fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
        assert!(lockfile.contains("version: 1.0.1"), "the lockfile must record 1.0.1:\n{lockfile}");

        fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
        crate::_utils::pnpm_in(&workspace)
            .with_args(["install", "--frozen-lockfile"])
            .assert()
            .success();
        assert_second("a frozen install from the warm store");

        drop((root, mock_instance));
    }
}

#[test]
fn install_keeps_a_deleted_local_tarball_installed() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    write_tarball(
        &workspace,
        "pkg-from-tarball.tgz",
        &serde_json::json!({ "name": "pkg-from-tarball", "version": "1.0.0" }),
    );
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "1.0.0",
            "dependencies": { "pkg-from-tarball": "file:./pkg-from-tarball.tgz" },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();
    fs::remove_file(workspace.join("pkg-from-tarball.tgz")).expect("delete local tarball");
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");

    crate::_utils::pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(workspace.join("node_modules/pkg-from-tarball/package.json").exists());

    drop((root, mock_instance));
}
