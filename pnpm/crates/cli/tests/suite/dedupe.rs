use crate::_utils::{
    importer_version,
    read_lockfile,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
    process::Command,
    time::{
        Duration,
        SystemTime,
    },
};

fn pnpm_at(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .without_ambient_pnpm_config()
}

#[test]
fn dedupe_preserves_auto_installed_peer_with_a_newer_major_in_another_importer() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write workspace");
    for (directory, dependencies) in [
        ("app", serde_json::json!({ "@pnpm.e2e/wants-peer-c-1": "1.0.0" })),
        ("wpkg", serde_json::json!({ "@pnpm.e2e/peer-c": "^2.0.0" })),
    ] {
        let project = workspace.join("packages").join(directory);
        fs::create_dir_all(&project).expect("create project");
        fs::write(
            project.join("package.json"),
            serde_json::json!({
                "name": directory,
                "version": "1.0.0",
                "devDependencies": dependencies,
            })
            .to_string(),
        )
        .expect("write project manifest");
    }

    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let installed = fs::read_to_string(&lockfile_path).expect("read installed lockfile");
    eprintln!("installed lockfile:\n{installed}");
    assert_eq!(
        importer_version(
            &read_lockfile(&lockfile_path),
            "packages/app",
            "@pnpm.e2e/wants-peer-c-1"
        ),
        "1.0.0(@pnpm.e2e/peer-c@1.0.1)",
    );
    for _ in 0..3 {
        pnpm_at(&workspace)
            .with_args(["dedupe", "--check", "--lockfile-only"])
            .assert()
            .success();
        pnpm_at(&workspace)
            .with_args(["dedupe", "--lockfile-only"])
            .assert()
            .success();
        let deduped = fs::read_to_string(&lockfile_path).expect("read deduped lockfile");
        eprintln!("deduped lockfile:\n{deduped}");
        assert_eq!(deduped, installed);
    }
    fs::write(
        &lockfile_path,
        installed.replace("(@pnpm.e2e/peer-c@1.0.1)", "(@pnpm.e2e/peer-c@2.0.0)"),
    )
    .expect("write lockfile with an incompatible peer");
    pnpm_at(&workspace)
        .with_args(["dedupe", "--lockfile-only"])
        .assert()
        .success();
    let repaired = fs::read_to_string(&lockfile_path).expect("read repaired lockfile");
    eprintln!("repaired lockfile:\n{repaired}");
    assert_eq!(repaired, installed);
    pnpm_at(&workspace)
        .with_args(["dedupe", "--check", "--lockfile-only"])
        .assert()
        .success();
    drop((root, npmrc_info));
}

/// Only `packages/a` installs the root's optional peer, so the root leaves
/// it unbound, and `dedupe` keeps the lockfile install wrote:
/// <https://github.com/pnpm/pnpm/issues/16447>.
#[test]
fn dedupe_check_passes_after_install_with_an_optional_peer_another_project_installs() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write workspace");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "private": true,
            "devDependencies": {
                "@pnpm.e2e/foo": "^2.0.0",
                "@pnpm.e2e/has-optional-requires-any-foo-peer": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write root manifest");
    let project = workspace.join("packages/a");
    fs::create_dir_all(&project).expect("create project");
    fs::write(
        project.join("package.json"),
        serde_json::json!({
            "name": "a",
            "version": "1.0.0",
            "devDependencies": {
                "@pnpm.e2e/foo": "^1.0.0",
                "@pnpm.e2e/has-optional-requires-any-foo-peer": "1.0.0",
                "@pnpm.e2e/requires-any-foo": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write project manifest");

    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let installed = fs::read_to_string(&lockfile_path).expect("read installed lockfile");
    eprintln!("installed lockfile:\n{installed}");
    assert!(
        !importer_version(
            &read_lockfile(&lockfile_path),
            ".",
            "@pnpm.e2e/has-optional-requires-any-foo-peer",
        )
        .contains("@pnpm.e2e/requires-any-foo@"),
        "the root must not bind its optional peer to the copy packages/a installs",
    );

    pnpm_at(&workspace)
        .with_args(["dedupe", "--check", "--lockfile-only"])
        .assert()
        .success();
    pnpm_at(&workspace)
        .with_args(["dedupe", "--lockfile-only"])
        .assert()
        .success();
    let deduped = fs::read_to_string(&lockfile_path).expect("read deduped lockfile");
    eprintln!("deduped lockfile:\n{deduped}");
    assert_eq!(deduped, installed);
    drop((root, npmrc_info));
}

#[test]
fn dedupe_writes_lockfile() {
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
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    pacquet
        .with_arg("dedupe")
        .assert()
        .success();

    assert!(lockfile_path.exists(), "dedupe must create pnpm-lock.yaml");
    let lockfile = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    assert!(
        lockfile.contains("@pnpm.e2e/pkg-with-1-dep"),
        "lockfile must record the dependency:\n{lockfile}",
    );

    drop((root, mock_instance));
}

/// The registry requests of `dedupe_args` run on the metadata cache that
/// locking a pinned dependency left behind.
fn warm_cache_dedupe_requests(
    lockfile_format: Option<&str>,
    dedupe_args: &[&str],
) -> Vec<pnpm_testing_utils_registry::registry::RecordedRequest> {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_recording_mocked_registry_without_fields(&[]);
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    if let Some(format) = lockfile_format {
        crate::_utils::append_workspace_yaml_key(
            &workspace,
            "lockfile",
            format!("{{format: {format}}}"),
        );
    }
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/deprecated": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    assert!(!mock_instance.take_requests().is_empty(), "the install must fill the cache");

    pnpm_at(&workspace)
        .with_args(dedupe_args)
        .assert()
        .success();

    let requests = mock_instance.take_requests();
    drop((root, mock_instance));
    requests
}

#[test]
fn dedupe_check_reads_cached_registry_metadata_for_locked_versions() {
    assert_eq!(warm_cache_dedupe_requests(None, &["dedupe", "--check"]), []);
}

#[test]
fn dedupe_reads_cached_registry_metadata_for_locked_versions() {
    for lockfile_format in [None, Some("v13")] {
        assert_eq!(
            warm_cache_dedupe_requests(lockfile_format, &["dedupe", "--lockfile-only"]),
            [],
            "{lockfile_format:?}",
        );
    }
}

#[test]
fn dedupe_reuses_the_verification_of_a_lockfile_saved_in_a_format_that_omits_fields() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_recording_mocked_registry_without_fields(&[]);
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("pnpm-workspace.yaml"), "lockfile:\n  format: v13\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "@pnpm.e2e/deprecated": "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let output = pnpm_at(&workspace)
        .with_args(["dedupe", "--lockfile-only", "--reporter=ndjson"])
        .output()
        .expect("run dedupe");
    let ndjson = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{ndjson}");
    assert!(
        ndjson
            .lines()
            .any(|line| {
                line.contains(r#""name":"pnpm:lockfile-verification""#)
                    && line.contains(r#""status":"cached""#)
            }),
        "{ndjson}",
    );
    drop((root, mock_instance));
}

#[test]
fn dedupe_materializes_node_modules_unless_lockfile_only() {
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
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_args(["dedupe", "--lockfile-only"])
        .assert()
        .success();

    assert!(
        workspace.join("pnpm-lock.yaml").exists(),
        "dedupe --lockfile-only must write pnpm-lock.yaml",
    );
    assert!(
        !workspace.join("node_modules").exists(),
        "dedupe --lockfile-only must not create node_modules",
    );

    let pacquet =
        Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(&workspace);
    pacquet
        .with_arg("dedupe")
        .assert()
        .success();

    assert!(
        workspace.join("node_modules/@pnpm.e2e/pkg-with-1-dep").exists(),
        "dedupe must link the dependency into node_modules",
    );

    drop((root, mock_instance));
}

#[test]
fn dedupe_check_does_not_materialize_nor_write_lockfile() {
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
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_args(["dedupe", "--lockfile-only"])
        .assert()
        .success();

    let pacquet_check =
        Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(&workspace);

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    assert!(lockfile_path.exists(), "dedupe must create pnpm-lock.yaml");
    let lockfile_before = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");

    pacquet_check
        .with_args(["dedupe", "--check"])
        .assert()
        .success();

    assert!(
        !workspace.join("node_modules").exists(),
        "dedupe --check must not create node_modules",
    );
    let lockfile_after = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    assert_eq!(lockfile_before, lockfile_after, "dedupe --check must not modify pnpm-lock.yaml");

    drop((root, mock_instance));
}

/// What anything watching a lockfile can tell apart. A file replaced by one
/// with the same content still has a new inode and a new modification time.
#[derive(Debug, PartialEq, Eq)]
struct LockfileFingerprint {
    content: Vec<u8>,
    modified: SystemTime,
    #[cfg(unix)]
    inode: u64,
}

fn lockfile_fingerprint(path: &Path) -> LockfileFingerprint {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt as _;
    let metadata = fs::metadata(path).expect("stat the lockfile");
    LockfileFingerprint {
        content: fs::read(path).expect("read the lockfile"),
        modified: metadata.modified().expect("read the lockfile's modification time"),
        #[cfg(unix)]
        inode: metadata.ino(),
    }
}

/// Moves the lockfile's modification time into the past, so that any later
/// write to it changes the time however quickly the write follows.
fn backdate_lockfile(path: &Path) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(SystemTime::now() - Duration::from_hours(1)))
        .expect("backdate the lockfile");
}

/// Runs `pnpm dedupe --check` and asserts it exits with `expected_code` while
/// leaving every lockfile as it found it: not rewritten, not replaced.
fn assert_dedupe_check_leaves_lockfiles_untouched(
    workspace: &Path,
    lockfiles: &[PathBuf],
    expected_code: i32,
) {
    let before: Vec<_> = lockfiles
        .iter()
        .map(|path| lockfile_fingerprint(path))
        .collect();
    let output = pnpm_at(workspace)
        .with_args(["dedupe", "--check"])
        .output()
        .expect("run pnpm dedupe --check");
    assert_eq!(output.status.code(), Some(expected_code), "dedupe --check: {output:?}");
    let reported_issues =
        String::from_utf8_lossy(&output.stdout).contains("ERR_PNPM_DEDUPE_CHECK_ISSUES");
    assert_eq!(reported_issues, expected_code != 0, "dedupe --check: {output:?}");
    for (path, before) in lockfiles.iter().zip(before) {
        assert_eq!(
            lockfile_fingerprint(path),
            before,
            "dedupe --check replaced {}",
            path.display(),
        );
    }
}

/// A workspace as a user has it after `pnpm install`: modules on disk and
/// lockfiles dated well before the check runs.
fn install_catalog_workspace(workspace: &Path, shared: bool) -> Vec<PathBuf> {
    create_catalog_projects(workspace);
    write_catalog_workspace(workspace, shared, "1.0.0");
    pnpm_at(workspace)
        .with_arg("install")
        .assert()
        .success();
    let lockfiles = if shared {
        vec![workspace.join("pnpm-lock.yaml")]
    } else {
        [".", "packages/a", "packages/b"]
            .map(|dir| workspace.join(dir).join("pnpm-lock.yaml"))
            .to_vec()
    };
    for path in &lockfiles {
        backdate_lockfile(path);
    }
    lockfiles
}

fn write_single_project_manifest(workspace: &Path, version: &str) {
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/dep-of-pkg-with-1-dep": version,
            },
        })
        .to_string(),
    )
    .expect("write package.json");
}

fn install_single_project(workspace: &Path) -> Vec<PathBuf> {
    write_single_project_manifest(workspace, "100.0.0");
    pnpm_at(workspace)
        .with_arg("install")
        .assert()
        .success();
    let lockfile = workspace.join("pnpm-lock.yaml");
    backdate_lockfile(&lockfile);
    vec![lockfile]
}

#[test]
fn dedupe_check_never_replaces_the_lockfile_when_it_finds_no_issues() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let lockfiles = install_single_project(&workspace);

    assert_dedupe_check_leaves_lockfiles_untouched(&workspace, &lockfiles, 0);

    drop((root, mock_instance));
}

#[test]
fn dedupe_check_never_replaces_the_lockfile_when_it_reports_issues() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let lockfiles = install_single_project(&workspace);
    write_single_project_manifest(&workspace, "100.1.0");

    assert_dedupe_check_leaves_lockfiles_untouched(&workspace, &lockfiles, 1);

    drop((root, mock_instance));
}

#[test]
fn dedupe_check_never_replaces_the_lockfiles_of_a_workspace_when_it_finds_no_issues() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    for shared in [false, true] {
        let lockfiles = install_catalog_workspace(&workspace, shared);

        assert_dedupe_check_leaves_lockfiles_untouched(&workspace, &lockfiles, 0);
    }
    drop((root, npmrc_info));
}

#[test]
fn dedupe_check_never_replaces_the_lockfiles_of_a_workspace_when_it_reports_issues() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    for shared in [false, true] {
        let lockfiles = install_catalog_workspace(&workspace, shared);
        write_catalog_workspace(&workspace, shared, "1.2.0");

        assert_dedupe_check_leaves_lockfiles_untouched(&workspace, &lockfiles, 1);
    }
    drop((root, npmrc_info));
}

/// The lockfile was written before the registry deprecated a locked version.
#[test]
fn dedupe_check_ignores_a_deprecation_the_lockfile_does_not_record() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/deprecated": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let recorded = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    assert!(
        !recorded.contains(r#""deprecated":"#),
        "v13 lockfiles do not record deprecations:\n{recorded}",
    );
    backdate_lockfile(&lockfile_path);

    assert_dedupe_check_leaves_lockfiles_untouched(&workspace, &[lockfile_path], 0);

    drop((root, mock_instance));
}

/// The lockfile was written when the registry only reported the `sha1`
/// shasum of a locked version, and it now reports its `sha512` integrity.
#[test]
fn dedupe_check_ignores_an_integrity_the_registry_now_reports_with_another_algorithm() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/dep-of-pkg-with-1-dep": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let recorded = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    let integrity_start =
        recorded.find(r#""integrity": "sha512-"#).expect("the lockfile records a sha512 integrity")
            + r#""integrity": ""#.len();
    let integrity_end = integrity_start
        + recorded[integrity_start..].find('"').expect("the integrity quote closes");
    let stale = format!(
        "{}sha1-896/ULXBYCvzkqy0Er0z/W1+T5g={}",
        &recorded[..integrity_start],
        &recorded[integrity_end..],
    );
    fs::write(&lockfile_path, &stale).expect("write the sha1 lockfile");
    backdate_lockfile(&lockfile_path);

    assert_dedupe_check_leaves_lockfiles_untouched(&workspace, &[lockfile_path], 0);

    drop((root, mock_instance));
}

#[test]
fn dedupe_check_rejects_a_malformed_modules_manifest() {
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
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile_before = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    fs::write(workspace.join("node_modules/.modules.yaml"), "not: [valid")
        .expect("corrupt modules manifest");

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["dedupe", "--check"])
        .output()
        .expect("run dedupe check");
    assert!(!output.status.success(), "dedupe check must reject malformed .modules.yaml");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Failed to parse")
            && stderr.contains("node_modules")
            && stderr.contains(".modules.yaml")
            && stderr.contains("<input>:1:6"),
        "dedupe check must report the malformed modules manifest:\n{stderr}",
    );

    let lockfile_after = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    assert_eq!(lockfile_before, lockfile_after);

    drop((root, mock_instance));
}

#[test]
fn dedupe_check_keeps_valid_lockfile_pins() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let manifest_path = workspace.join("package.json");
    let manifest = |version: &str| {
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/dep-of-pkg-with-1-dep": version,
            },
        })
        .to_string()
    };
    fs::write(&manifest_path, manifest("100.0.0")).expect("write package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let mut lockfile = crate::_utils::read_lockfile(&lockfile_path);
    fs::write(&manifest_path, manifest("^100.0.0")).expect("rewrite package.json");
    let root_importer = lockfile.importers
        .values_mut()
        .next()
        .expect("root importer");
    root_importer.dependencies
        .as_mut()
        .expect("dependencies")
        .get_mut(&"@pnpm.e2e/dep-of-pkg-with-1-dep".parse().unwrap())
        .expect("dep-of-pkg-with-1-dep")
        .specifier = "^100.0.0".to_string();
    lockfile
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("save rewritten lockfile");
    let lockfile_before = fs::read_to_string(&lockfile_path).expect("read rewritten lockfile");

    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["dedupe", "--check"])
        .assert()
        .success();

    let lockfile_after = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    assert_eq!(lockfile_before, lockfile_after, "dedupe must preserve a valid existing pin");

    drop((root, mock_instance));
}

/// pnpm's dedupe points at `pnpm peers check` when the install it runs
/// leaves peer-dependency issues behind, so the two commands agree.
#[test]
fn dedupe_warns_about_peer_dependency_issues() {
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
            "dependencies": {
                "@pnpm.e2e/has-foo100-peer": "1.0.0",
                "@pnpm.e2e/foo": "2.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    let output = pacquet
        .with_arg("dedupe")
        .output()
        .expect("run pnpm dedupe");
    assert!(output.status.success(), "dedupe must succeed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(
        stdout.contains(r#"has issues: @pnpm.e2e/foo (see "pnpm peers check")"#),
        "stdout:\n{stdout}",
    );

    let peers = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["peers", "check"])
        .output()
        .expect("run pnpm peers check");
    assert_eq!(peers.status.code(), Some(1), "peers check must confirm the issues: {peers:?}");

    drop((root, mock_instance));
}

/// `strictPeerDependencies: true` turns the same peer-dependency issues
/// [`dedupe_warns_about_peer_dependency_issues`] only warns about into a
/// hard failure, matching the TypeScript CLI's `ERR_PNPM_PEER_DEP_ISSUES`.
#[test]
fn dedupe_fails_on_peer_dependency_issues_when_strict() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(workspace.join("pnpm-workspace.yaml"), "strictPeerDependencies: true\n")
        .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/has-foo100-peer": "1.0.0",
                "@pnpm.e2e/foo": "2.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    let output = pacquet
        .with_arg("dedupe")
        .output()
        .expect("run pnpm dedupe");
    assert!(
        !output.status.success(),
        "dedupe must fail when strictPeerDependencies is true: {output:?}",
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(stderr.contains("ERR_PNPM_PEER_DEP_ISSUES"), "stderr:\n{stderr}");
    assert!(stderr.contains("Unmet peer dependencies"), "stderr:\n{stderr}");
    assert!(stderr.contains("@pnpm.e2e/foo"), "stderr:\n{stderr}");
    assert!(stderr.contains("Wanted:"), "stderr:\n{stderr}");
    assert!(stderr.contains("strictPeerDependencies: false"), "stderr:\n{stderr}");
    assert!(!stderr.contains("autoInstallPeers: true"), "stderr:\n{stderr}");

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    assert!(!lockfile_path.exists(), "dedupe must not save the graph it rejected");

    drop((root, mock_instance));
}

/// A peer nothing installed at all also earns the `autoInstallPeers` hint,
/// which the bad-peer failure above leaves out.
#[test]
fn dedupe_strict_failure_hints_at_auto_install_peers_for_a_missing_peer() {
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
        "strictPeerDependencies: true\nautoInstallPeers: false\n",
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/has-foo100-peer": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    let output = pacquet
        .with_arg("dedupe")
        .output()
        .expect("run pnpm dedupe");
    assert!(
        !output.status.success(),
        "dedupe must fail when strictPeerDependencies is true: {output:?}",
    );
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    assert!(stderr.contains("missing peer"), "stderr:\n{stderr}");
    assert!(stderr.contains("autoInstallPeers: true"), "stderr:\n{stderr}");
    assert!(stderr.contains("strictPeerDependencies: false"), "stderr:\n{stderr}");

    drop((root, mock_instance));
}

/// A `--check` run that would rewrite the lockfile reports what it would
/// change, under pnpm's `ERR_PNPM_DEDUPE_CHECK_ISSUES`.
#[test]
fn dedupe_check_reports_the_lockfile_diff() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    let manifest_path = workspace.join("package.json");
    let manifest = |version: &str| {
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/dep-of-pkg-with-1-dep": version,
            },
        })
        .to_string()
    };
    fs::write(&manifest_path, manifest("100.0.0")).expect("write package.json");
    pacquet
        .with_arg("dedupe")
        .assert()
        .success();

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile_before = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    fs::write(&manifest_path, manifest("100.1.0")).expect("rewrite package.json");

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["dedupe", "--check"])
        .output()
        .expect("run pnpm dedupe --check");

    assert_eq!(output.status.code(), Some(1), "a would-change lockfile must exit 1: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    eprintln!("STDOUT:\n{stdout}");
    assert!(stderr.is_empty(), "stderr:\n{stderr}");
    assert!(
        stdout.contains("Progress: resolved 1, reused 0, downloaded 0, added 0, done"),
        "stdout:\n{stdout}",
    );
    assert!(stdout.contains("ERR_PNPM_DEDUPE_CHECK_ISSUES"), "stdout:\n{stdout}");
    assert!(stdout.contains("Dedupe --check found changes to the lockfile"), "stdout:\n{stdout}");
    assert!(
        stdout.contains("Importers")
            && stdout.contains("@pnpm.e2e/dep-of-pkg-with-1-dep 100.0.0 → 100.1.0"),
        "the importer's resolved version change must be rendered; stdout:\n{stdout}",
    );
    assert!(
        stdout.contains("Packages")
            && stdout.contains("+ @pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0")
            && stdout.contains("- @pnpm.e2e/dep-of-pkg-with-1-dep@100.0.0"),
        "the added and removed snapshots must be rendered; stdout:\n{stdout}",
    );
    assert!(stdout.contains("Run pnpm dedupe to apply the changes above."), "stdout:\n{stdout}");
    assert!(
        stdout.ends_with("Run pnpm dedupe to apply the changes above.\n\n"),
        "stdout:\n{stdout}",
    );

    let ndjson_output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["dedupe", "--check", "--reporter=ndjson"])
        .output()
        .expect("run pnpm dedupe --check with the ndjson reporter");
    assert_eq!(ndjson_output.status.code(), Some(1), "ndjson check: {ndjson_output:?}");
    assert!(ndjson_output.stdout.is_empty(), "ndjson stdout: {ndjson_output:?}");
    let ndjson_stderr = String::from_utf8(ndjson_output.stderr).expect("stderr is UTF-8");
    let ndjson_records = ndjson_stderr
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .map(|value| value.expect("valid NDJSON"))
        .collect::<Vec<_>>();
    assert!(
        ndjson_records
            .iter()
            .any(|record| {
                record["name"] == "pnpm:progress"
                    && record["status"] == "resolved"
                    && record["packageId"] == "@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0"
            }),
        "ndjson stderr:\n{ndjson_stderr}",
    );
    assert!(
        ndjson_records
            .iter()
            .any(|record| {
                record["name"] == "pnpm"
                    && record["level"] == "error"
                    && record["err"]["code"] == "ERR_PNPM_DEDUPE_CHECK_ISSUES"
                    && record["dedupeCheckIssues"]["packageIssuesByDepPath"]["added"]
                        == serde_json::json!(["@pnpm.e2e/dep-of-pkg-with-1-dep@100.1.0"])
            }),
        "ndjson stderr:\n{ndjson_stderr}",
    );

    let silent_output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["dedupe", "--check", "--reporter=silent"])
        .output()
        .expect("run pnpm dedupe --check with the silent reporter");
    assert_eq!(silent_output.status.code(), Some(1), "silent check: {silent_output:?}");
    assert!(silent_output.stdout.is_empty(), "silent stdout: {silent_output:?}");
    assert!(silent_output.stderr.is_empty(), "silent stderr: {silent_output:?}");

    let lockfile_after = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    assert_eq!(lockfile_before, lockfile_after, "dedupe --check must not modify pnpm-lock.yaml");

    drop((root, mock_instance));
}

/// `--check` must not write loose-mode `minimumReleaseAge` picks to
/// `minimumReleaseAgeExclude`, the check contract is "mutate nothing"
/// (see the lockfile guard in `DedupeArgs::run`).
#[test]
fn dedupe_check_does_not_persist_minimum_release_age_excludes() {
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
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    // 100 years: every version the mocked registry serves is immature, so
    // the fresh resolve behind `dedupe --check` records loose-mode picks.
    // An explicit cutoff turns strict mode on by default, which would abort
    // the resolve before the check can report its diff.
    let workspace_manifest_path = workspace.join("pnpm-workspace.yaml");
    fs::write(
        &workspace_manifest_path,
        "minimumReleaseAge: 52560000\nminimumReleaseAgeStrict: false\n",
    )
    .expect("write pnpm-workspace.yaml");
    let manifest_before =
        fs::read_to_string(&workspace_manifest_path).expect("read pnpm-workspace.yaml");

    let output = pacquet
        .with_args(["dedupe", "--check"])
        .output()
        .expect("run dedupe check");
    assert!(!output.status.success(), "no lockfile exists, so the check must report a diff");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("Dedupe --check found changes to the lockfile"),
        "the failure must be the check diff itself, not an earlier error; stdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );

    let manifest_after =
        fs::read_to_string(&workspace_manifest_path).expect("read pnpm-workspace.yaml");
    assert_eq!(
        manifest_before, manifest_after,
        "dedupe --check must not modify pnpm-workspace.yaml",
    );

    drop((root, mock_instance));
}

fn strip_peer_from_dep_map(
    deps: Option<
        &mut std::collections::HashMap<pnpm_lockfile::PkgName, pnpm_lockfile::SnapshotDepRef>,
    >,
    suffix: &str,
) {
    let Some(deps) = deps else { return };
    for dep_ref in deps.values_mut() {
        *dep_ref = dep_ref
            .to_string()
            .replace(suffix, "")
            .parse()
            .unwrap();
    }
}

fn strip_snapshot_entry_peer(entry: &mut pnpm_lockfile::SnapshotEntry, suffix: &str, peer: &str) {
    strip_peer_from_dep_map(entry.dependencies.as_mut(), suffix);
    strip_peer_from_dep_map(entry.optional_dependencies.as_mut(), suffix);
    let Some(trans) = entry.transitive_peer_dependencies.as_mut() else { return };
    trans.retain(|name| name != peer);
    if trans.is_empty() {
        entry.transitive_peer_dependencies = None;
    }
}

fn strip_importer_peer_suffix(importer: &mut pnpm_lockfile::ProjectSnapshot, suffix: &str) {
    let maps = [
        &mut importer.dependencies,
        &mut importer.dev_dependencies,
        &mut importer.optional_dependencies,
    ];
    for dep_map in maps.into_iter().flatten() {
        for resolved in dep_map.values_mut() {
            resolved.version = resolved.version
                .to_string()
                .replace(suffix, "")
                .parse()
                .unwrap();
        }
    }
}

fn strip_hoisted_peer_suffix(lockfile: &mut pnpm_lockfile::Lockfile, suffix: &str, peer: &str) {
    let snapshots = std::mem::take(&mut lockfile.snapshots).unwrap();
    lockfile.snapshots = Some(
        snapshots
            .into_iter()
            .map(|(key, mut entry)| {
                let stripped_key: pnpm_lockfile::PackageKey = key
                    .to_string()
                    .replace(suffix, "")
                    .parse()
                    .unwrap();
                strip_snapshot_entry_peer(&mut entry, suffix, peer);
                (stripped_key, entry)
            })
            .collect(),
    );
    for importer in lockfile.importers.values_mut() {
        strip_importer_peer_suffix(importer, suffix);
    }
}

/// A lockfile whose snapshot keys carry no `(peer)` segment for an
/// optional peer that only a sibling's subtree provides (the shape
/// pnpm 11 writes for this graph) must be re-keyed completely.
/// The graph mirrors pnpm/pnpm#14455: `optional-peer-c-consumer` and its
/// auto-installed peer both reach `optional-peer-c-host`, whose optional
/// `peer-c` is provided by `abc-regular-deps`. One `dedupe` pass must
/// re-key every affected snapshot (the consumer's own key included)
/// and a second pass must change nothing.
#[test]
fn dedupe_re_keys_a_hoisted_optional_peer_in_one_pass() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/abc-regular-deps": "1.0.0",
                "@pnpm.e2e/optional-peer-c-consumer": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let converged = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    let consumer_key = concat!(
        "@pnpm.e2e/optional-peer-c-consumer@1.0.0",
        "(@pnpm.e2e/optional-peer-c-consumer-peer@1.0.0(@pnpm.e2e/peer-c@1.0.0))",
        "(@pnpm.e2e/peer-c@1.0.0)",
    );
    let parsed_converged = crate::_utils::read_lockfile(&lockfile_path);
    let converged_keys = parsed_converged.snapshots
        .iter()
        .flatten()
        .map(|(key, _)| key.to_string())
        .collect::<Vec<_>>();
    assert!(
        converged_keys
            .iter()
            .any(|key| key == consumer_key),
        "a fresh resolution must hoist peer-c into the consumer's key: {converged_keys:#?}\n{converged}",
    );

    let mut stale_lockfile = parsed_converged;
    let unhoisted_host_key: pnpm_lockfile::PackageKey =
        "@pnpm.e2e/optional-peer-c-host@1.0.0".parse().unwrap();
    let old_host_key = stale_lockfile.snapshots
        .as_ref()
        .unwrap()
        .keys()
        .find(|key| key.to_string().starts_with("@pnpm.e2e/optional-peer-c-host@"))
        .unwrap()
        .clone();
    let snapshots = stale_lockfile.snapshots.as_mut().unwrap();
    snapshots.remove(&old_host_key);
    snapshots.insert(unhoisted_host_key, pnpm_lockfile::SnapshotEntry::default());
    strip_hoisted_peer_suffix(&mut stale_lockfile, "(@pnpm.e2e/peer-c@1.0.0)", "@pnpm.e2e/peer-c");
    stale_lockfile
        .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
        .expect("write the pre-hoisting lockfile");

    pnpm_at(&workspace)
        .with_args(["dedupe", "--lockfile-only"])
        .assert()
        .success();
    let first_pass = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    eprintln!("first pass:\n{first_pass}\nfresh resolution:\n{converged}");
    assert_eq!(first_pass, converged, "one dedupe pass must reach the fresh resolution");

    pnpm_at(&workspace)
        .with_args(["dedupe", "--lockfile-only"])
        .assert()
        .success();
    let second_pass = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    eprintln!("second pass:\n{second_pass}");
    assert_eq!(second_pass, first_pass, "a second dedupe pass must change nothing");

    drop((root, mock_instance));
}

fn write_catalog_workspace(workspace: &Path, shared: bool, version: &str) {
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!(
            "packages:\n  - packages/*\nsharedWorkspaceLockfile: {shared}\ncatalog:\n  '@pnpm.e2e/foo': {version}\n",
        ),
    ).expect("write workspace");
}

fn create_catalog_projects(workspace: &Path) {
    for (directory, name) in [(".", "root"), ("packages/a", "pkg-a"), ("packages/b", "pkg-b")] {
        let project = workspace.join(directory);
        fs::create_dir_all(&project).expect("create project");
        fs::write(
            project.join("package.json"),
            serde_json::json!({
                "name": name,
                "version": "1.0.0",
                "dependencies": { "@pnpm.e2e/foo": "catalog:" },
            })
            .to_string(),
        )
        .expect("write project manifest");
    }
}

fn catalog_lockfile_version(workspace: &Path, project: &str, shared: bool) -> String {
    let (path, importer) = if shared {
        (workspace.join("pnpm-lock.yaml"), project)
    } else {
        (workspace.join(project).join("pnpm-lock.yaml"), ".")
    };
    importer_version(&read_lockfile(&path), importer, "@pnpm.e2e/foo")
}

#[test]
fn dedupe_recurses_into_dedicated_lockfiles() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    for options in [vec![], vec!["-r"], vec!["--workspace-concurrency=1", "--no-sort"]] {
        create_catalog_projects(&workspace);
        write_catalog_workspace(&workspace, false, "1.0.0");
        pnpm_at(&workspace)
            .with_args(["install", "--lockfile-only"])
            .assert()
            .success();
        write_catalog_workspace(&workspace, false, "1.2.0");
        pnpm_at(&workspace)
            .with_args(["dedupe", "--lockfile-only"])
            .with_args(options)
            .assert()
            .success();
        for project in [".", "packages/a", "packages/b"] {
            assert_eq!(catalog_lockfile_version(&workspace, project, false), "1.2.0");
        }
    }
    drop((root, npmrc_info));
}

#[test]
fn dedupe_filters_workspace_projects_and_checks_without_writing() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    for shared in [false, true] {
        create_catalog_projects(&workspace);
        write_catalog_workspace(&workspace, shared, "1.0.0");
        pnpm_at(&workspace)
            .with_args(["install", "--lockfile-only"])
            .assert()
            .success();
        write_catalog_workspace(&workspace, shared, "1.2.0");
        let lockfiles = if shared {
            vec![workspace.join("pnpm-lock.yaml")]
        } else {
            [".", "packages/a", "packages/b"]
                .map(|dir| workspace.join(dir).join("pnpm-lock.yaml"))
                .to_vec()
        };
        let snapshots: Vec<_> = lockfiles
            .iter()
            .map(fs::read)
            .map(Result::unwrap)
            .collect();
        pnpm_at(&workspace)
            .with_args(["dedupe", "--check", "-F", "pkg-a"])
            .assert()
            .failure();
        for (path, snapshot) in lockfiles.iter().zip(snapshots) {
            assert_eq!(fs::read(path).unwrap(), snapshot);
        }
        pnpm_at(&workspace)
            .with_args(["dedupe", "--lockfile-only", "-F", "pkg-a"])
            .assert()
            .success();
        assert_eq!(catalog_lockfile_version(&workspace, "packages/a", shared), "1.2.0");
        let unselected_version = if shared { "1.2.0" } else { "1.0.0" };
        assert_eq!(catalog_lockfile_version(&workspace, "packages/b", shared), unselected_version);
        assert_eq!(catalog_lockfile_version(&workspace, ".", shared), unselected_version);
        pnpm_at(&workspace)
            .with_args(["dedupe", "--lockfile-only", "-F", "pkg-b", "--workspace-root"])
            .assert()
            .success();
        assert_eq!(catalog_lockfile_version(&workspace, "packages/b", shared), "1.2.0");
        assert_eq!(catalog_lockfile_version(&workspace, ".", shared), "1.2.0");
    }
    drop((root, npmrc_info));
}

#[test]
fn dedupe_honors_fail_if_no_match() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    for shared in [false, true] {
        create_catalog_projects(&workspace);
        write_catalog_workspace(&workspace, shared, "1.0.0");
        pnpm_at(&workspace)
            .with_args(["dedupe", "--lockfile-only", "-F", "no-such-pkg", "--fail-if-no-match"])
            .assert()
            .code(1);
        pnpm_at(&workspace)
            .with_args(["dedupe", "--lockfile-only", "-F", "no-such-pkg", "--no-fail-if-no-match"])
            .assert()
            .success();
        for project in [".", "packages/a", "packages/b"] {
            let path = workspace.join(project).join("pnpm-lock.yaml");
            assert!(!path.exists(), "empty selection wrote {}", path.display());
        }
    }
    drop((root, npmrc_info));
}

#[test]
fn dedupe_check_detects_config_dependency_changes_when_root_is_unselected() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    create_catalog_projects(&workspace);
    write_catalog_workspace(&workspace, false, "1.0.0");
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let lockfiles =
        [".", "packages/a", "packages/b"].map(|dir| workspace.join(dir).join("pnpm-lock.yaml"));
    let snapshots: Vec<_> = lockfiles
        .iter()
        .map(fs::read)
        .map(Result::unwrap)
        .collect();
    let workspace_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&workspace_path).unwrap();
    yaml.push_str("\nconfigDependencies:\n  '@pnpm.e2e/foo': 100.0.0\n");
    fs::write(&workspace_path, yaml).unwrap();

    let output = pnpm_at(&workspace)
        .with_args(["dedupe", "--check", "-F", "pkg-a"])
        .assert()
        .failure()
        .get_output()
        .clone();
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(stdout.contains("ERR_PNPM_DEDUPE_CHECK_ISSUES"), "stdout:\n{stdout}");
    // Config-dependency syncing records the new dependency in the root
    // lockfile's env document, as an install would, and changes nothing else.
    let root_lockfile = fs::read_to_string(&lockfiles[0]).unwrap();
    let (env_document, wanted_lockfile) = root_lockfile
        .strip_prefix("---\n")
        .and_then(|content| content.split_once("\n---\n"))
        .expect("the root lockfile starts with an env document");
    assert!(env_document.contains("'@pnpm.e2e/foo'"), "env document:\n{env_document}");
    assert_eq!(wanted_lockfile.as_bytes(), snapshots[0]);
    for (path, snapshot) in lockfiles.iter().zip(snapshots).skip(1) {
        assert_eq!(fs::read(path).unwrap(), snapshot);
    }
    drop((root, npmrc_info));
}

#[test]
fn dedupe_check_reports_config_dependency_changes_when_the_filter_selects_nothing() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    create_catalog_projects(&workspace);
    write_catalog_workspace(&workspace, true, "1.0.0");
    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let workspace_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&workspace_path).unwrap();
    yaml.push_str("\nconfigDependencies:\n  '@pnpm.e2e/foo': 100.0.0\n");
    fs::write(&workspace_path, yaml).unwrap();

    let output = pnpm_at(&workspace)
        .with_args(["dedupe", "--check", "-F", "no-such-project", "--no-fail-if-no-match"])
        .assert()
        .failure()
        .get_output()
        .clone();
    let stdout = String::from_utf8(output.stdout).expect("stdout is UTF-8");
    assert!(stdout.contains("ERR_PNPM_DEDUPE_CHECK_ISSUES"), "stdout:\n{stdout}");
    drop((root, npmrc_info));
}

#[test]
fn dedupe_warm_full_run_counts_each_reused_package_once() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();

    let manifest_path = workspace.join("package.json");
    fs::write(
        &manifest_path,
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    // Warm the store, mirroring the issue's `pnpm install --frozen-lockfile`
    // setup step.
    pacquet
        .with_arg("install")
        .assert()
        .success();

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["dedupe", "--reporter=ndjson"])
        .output()
        .expect("run pnpm dedupe with the ndjson reporter");
    assert!(output.status.success(), "dedupe must succeed: {output:?}");
    assert!(output.stdout.is_empty(), "ndjson stdout: {output:?}");
    let stderr = String::from_utf8(output.stderr).expect("stderr is UTF-8");
    let records = stderr
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .map(|value| value.expect("valid NDJSON"))
        .collect::<Vec<_>>();
    let package_ids = |status: &str| {
        records
            .iter()
            .filter(|record| record["name"] == "pnpm:progress")
            .filter(|record| record["status"] == status)
            .map(|record| {
                record["packageId"]
                    .as_str()
                    .expect("packageId is a string")
                    .to_string()
            })
            .collect::<Vec<_>>()
    };
    let resolved = package_ids("resolved");
    let found_in_store = package_ids("found_in_store");
    assert!(!resolved.is_empty(), "the warm dedupe run must resolve packages");
    assert!(!found_in_store.is_empty(), "the warm dedupe run must report reused packages");
    let mut unique_reused = found_in_store.clone();
    unique_reused.sort();
    unique_reused.dedup();
    assert_eq!(
        found_in_store.len(),
        unique_reused.len(),
        "each reused package must be reported exactly once: {found_in_store:?}",
    );
    assert!(
        found_in_store.len() <= resolved.len(),
        "reused ({}) must not exceed resolved ({})",
        found_in_store.len(),
        resolved.len(),
    );
    drop((root, npmrc_info));
}

/// Regression test for <https://github.com/pnpm/pnpm/issues/8867>: dedupe in a
/// workspace with circular peer dependencies must terminate promptly and produce
/// a clean, deduped lockfile without hanging or looping.
#[test]
fn dedupe_in_workspace_with_circular_peer_dependencies_terminates_promptly_and_dedupes() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nautoInstallPeers: false\n",
    )
    .expect("write workspace");

    for (directory, dependencies) in [
        (
            "pkg-a",
            serde_json::json!({
                "@pnpm.e2e/circular-peer-host": "1.0.0",
                "@pnpm.e2e/peer-c": "2.0.0",
                "@pnpm.e2e/dep-of-pkg-with-1-dep": "100.0.0",
            }),
        ),
        (
            "pkg-b",
            serde_json::json!({
                "@pnpm.e2e/circular-peer-host": "1.0.0",
                "@pnpm.e2e/dep-of-pkg-with-1-dep": "^100.0.0",
            }),
        ),
    ] {
        let project = workspace.join("packages").join(directory);
        fs::create_dir_all(&project).expect("create project");
        fs::write(
            project.join("package.json"),
            serde_json::json!({
                "name": directory,
                "version": "1.0.0",
                "dependencies": dependencies,
            })
            .to_string(),
        )
        .expect("write project manifest");
    }

    let pkg_b_manifest = workspace.join("packages/pkg-b/package.json");
    fs::write(
        &pkg_b_manifest,
        serde_json::json!({
            "name": "pkg-b",
            "version": "1.0.0",
            "dependencies": {
                "@pnpm.e2e/circular-peer-host": "1.0.0",
                "@pnpm.e2e/dep-of-pkg-with-1-dep": "100.1.0",
            },
        })
        .to_string(),
    )
    .expect("write initial pkg-b manifest");

    pnpm_at(&workspace)
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    fs::write(
        &pkg_b_manifest,
        serde_json::json!({
            "name": "pkg-b",
            "version": "1.0.0",
            "dependencies": {
                "@pnpm.e2e/circular-peer-host": "1.0.0",
                "@pnpm.e2e/dep-of-pkg-with-1-dep": "^100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write updated pkg-b manifest");

    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let lockfile_text = fs::read_to_string(&lockfile_path).expect("read initial lockfile text");
    fs::write(&lockfile_path, lockfile_text.replace("specifier: 100.1.0", "specifier: ^100.0.0"))
        .expect("update lockfile specifier");
    let initial_lockfile = read_lockfile(&lockfile_path);
    assert_eq!(
        importer_version(&initial_lockfile, "packages/pkg-a", "@pnpm.e2e/dep-of-pkg-with-1-dep"),
        "100.0.0",
    );
    assert_eq!(
        importer_version(&initial_lockfile, "packages/pkg-b", "@pnpm.e2e/dep-of-pkg-with-1-dep"),
        "100.1.0",
    );

    assert_cmd::Command::from_std(pnpm_at(&workspace))
        .args(["dedupe", "--check", "--lockfile-only"])
        .timeout(std::time::Duration::from_mins(1))
        .assert()
        .code(1);

    assert_cmd::Command::from_std(pnpm_at(&workspace))
        .args(["dedupe", "--lockfile-only"])
        .timeout(std::time::Duration::from_mins(1))
        .assert()
        .success();

    assert_cmd::Command::from_std(pnpm_at(&workspace))
        .args(["dedupe", "--check", "--lockfile-only"])
        .timeout(std::time::Duration::from_mins(1))
        .assert()
        .success();

    let lockfile = read_lockfile(&lockfile_path);
    let host = "@pnpm.e2e/circular-peer-host";
    let deduped = "1.0.0(@pnpm.e2e/peer-c@2.0.0)";
    assert_eq!(importer_version(&lockfile, "packages/pkg-a", host), deduped);
    // `pkg-b` does not install `peer-c`.
    assert_eq!(importer_version(&lockfile, "packages/pkg-b", host), "1.0.0");
    assert_eq!(
        importer_version(&lockfile, "packages/pkg-a", "@pnpm.e2e/dep-of-pkg-with-1-dep"),
        "100.0.0",
    );
    assert_eq!(
        importer_version(&lockfile, "packages/pkg-b", "@pnpm.e2e/dep-of-pkg-with-1-dep"),
        "100.0.0",
    );

    drop((root, npmrc_info));
}
