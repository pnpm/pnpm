mod global_status;

use crate::_utils;
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pipe_trait::Pipe;
use pnpm_store_dir::STORE_VERSION;
use pnpm_testing_utils_registry::{
    bin::CommandTempCwd,
    command_env::CommandTestExt,
};
use pretty_assertions::assert_eq;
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
    process::{
        Command,
        Stdio,
    },
};

fn pnpm_at(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .without_ambient_pnpm_config()
}

/// Canonicalize a path the same way the production CLI does. The CLI
/// runs `dunce::canonicalize` on `--dir` and threads that through to
/// `Config::current`, so on Windows the printed `storeDir` is the long
/// form (`C:\Users\runneradmin\...`) even when the surrounding test
/// runs in a `TEMP` directory whose env var resolves to the short DOS
/// form (`C:\Users\RUNNER~1\...`). Mirror that here so the expected
/// value matches what pacquet actually prints.
fn canonicalize(path: &Path) -> PathBuf {
    dunce::canonicalize(path).expect("canonicalize path")
}

#[test]
fn store_path_accepts_the_silent_shorthand() {
    // `--silent` / `-s` are universal shorthands for `--reporter=silent`
    // (pnpm expands them over argv before parsing); `pnpm store path
    // --silent` is how pnpm/setup queried the store dir historically, so
    // both spellings must keep working.
    for silent_arg in ["--silent", "-s"] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        fs::write(workspace.join("pnpm-workspace.yaml"), "storeDir: foo/bar\n")
            .expect("write to pnpm-workspace.yaml");

        let output = pacquet
            .with_args(["store", "path", silent_arg])
            .output()
            .expect("run pacquet store path with the silent shorthand");
        assert!(output.status.success(), "store path {silent_arg} must succeed: {output:?}");

        let normalize = |path: &str| path.replace('\\', "/");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim_end().pipe(normalize),
            canonicalize(&workspace)
                .join("foo/bar")
                .join(STORE_VERSION)
                .to_string_lossy()
                .pipe_as_ref(normalize),
        );

        drop(root);
    }
}

#[test]
fn store_path_should_return_store_dir_from_pnpm_workspace_yaml() {
    // `storeDir` is a project-structural setting, in pnpm 11 (and
    // pacquet) it's only honoured from `pnpm-workspace.yaml`, not `.npmrc`.
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

    eprintln!("Creating pnpm-workspace.yaml...");
    fs::write(workspace.join("pnpm-workspace.yaml"), "storeDir: foo/bar\n")
        .expect("write to pnpm-workspace.yaml");

    eprintln!("Executing pacquet store path...");
    let output = pacquet
        .with_args(["store", "path"])
        .output()
        .expect("run pacquet store path");
    dbg!(&output);

    eprintln!("Exit status code");
    assert!(output.status.success());

    eprintln!("Stdout");
    let normalize = |path: &str| path.replace('\\', "/");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end().pipe(normalize),
        canonicalize(&workspace)
            .join("foo/bar")
            .join(STORE_VERSION)
            .to_string_lossy()
            .pipe_as_ref(normalize),
    );

    drop(root);
}

#[test]
fn store_path_resolves_global_and_dotted_overrides_from_workspace_root() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n")
        .expect("write pnpm-workspace.yaml");
    let package_dir = workspace.join("packages/app");
    fs::create_dir_all(&package_dir).expect("create nested workspace package");

    for (store_arg, expected_name) in [
        ("--store-dir=global-store", "global-store"),
        ("--config.store-dir=dotted-store", "dotted-store"),
        ("--config.storeDir=camel-dotted-store", "camel-dotted-store"),
    ] {
        let output = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(root.path())
            .with_arg("--dir")
            .with_arg(&package_dir)
            .with_arg(store_arg)
            .with_args(["store", "path"])
            .output()
            .expect("run pacquet store path with override");
        eprintln!("stderr={}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim_end(),
            canonicalize(&workspace)
                .join(expected_name)
                .join(STORE_VERSION)
                .to_string_lossy(),
        );
    }

    drop(root);
}

#[test]
fn store_path_expands_a_quoted_home_override() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let home_dir = root.path().join("home");
    fs::create_dir_all(&home_dir).expect("create home directory");
    let output = pacquet
        .with_args(["store", "path", "--store-dir=~/pacquet-quoted-store"])
        .with_env("HOME", &home_dir)
        .with_env("USERPROFILE", &home_dir)
        .output()
        .expect("run pacquet store path with home-relative override");
    if !output.status.success() {
        eprintln!("stdout={}", String::from_utf8_lossy(&output.stdout));
        eprintln!("stderr={}", String::from_utf8_lossy(&output.stderr));
    }
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim_end(),
        home_dir
            .join("pacquet-quoted-store")
            .join(STORE_VERSION)
            .to_string_lossy(),
    );

    drop(root);
}

#[test]
fn empty_store_dir_override_restores_the_platform_default() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let default_output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["store", "path"])
        .output()
        .expect("read the default store path");
    eprintln!("default status={}", default_output.status);
    eprintln!("default stdout={}", String::from_utf8_lossy(&default_output.stdout));
    eprintln!("default stderr={}", String::from_utf8_lossy(&default_output.stderr));
    assert!(default_output.status.success());
    let default_store = String::from_utf8_lossy(&default_output.stdout).trim_end().to_owned();

    fs::write(workspace.join("pnpm-workspace.yaml"), "storeDir: yaml-store\n")
        .expect("write configured store directory");
    for store_arg in ["--store-dir=", "--config.store-dir=", "--config.storeDir="] {
        let output = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&workspace)
            .with_args(["store", "path", store_arg])
            .output()
            .expect("run store path with an empty override");
        eprintln!("stderr={}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim_end(), default_store);
    }

    drop(root);
}

#[test]
fn store_status_reports_an_untouched_store() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } =
        CommandTempCwd::init().add_mocked_registry();
    pacquet
        .with_arg("add")
        .with_arg("is-odd@3.0.1")
        .assert()
        .success();

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["store", "status"])
        .output()
        .expect("run pacquet store status");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stderr={stderr}");
    assert!(output.status.success(), "store status must succeed on a clean store");
    assert!(stderr.contains("Packages in the store are untouched"), "stderr={stderr}");
}

#[test]
fn store_status_reports_a_package_edited_after_it_was_linked_out() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } =
        CommandTempCwd::init().add_mocked_registry();
    pacquet
        .with_arg("add")
        .with_arg("is-odd@3.0.1")
        .assert()
        .success();

    let installed_index = workspace.join("node_modules/.pnpm/is-odd@3.0.1/node_modules/is-odd");
    fs::write(installed_index.join("index.js"), "module.exports = 'tampered'\n")
        .expect("edit the installed package");

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["store", "status"])
        .output()
        .expect("run pacquet store status");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stderr={stderr}");
    assert!(!output.status.success(), "store status must fail once a package is modified");
    assert!(stderr.contains("ERR_PNPM_MODIFIED_DEPENDENCY"), "stderr={stderr}");
    assert!(stderr.contains("is-odd@3.0.1"), "stderr={stderr}");
    assert!(!stderr.contains("help:"), "stderr={stderr}");
    assert!(!stderr.contains("--force"), "stderr={stderr}");
}

/// A package resolved against peer dependencies materializes into a
/// peer-suffixed slot (`<name>@<version>_<peer>@<version>`), which is
/// also the dep path that `snapshots:` and `.modules.yaml.skipped`
/// record. Checking the bare `name@version` directory finds nothing on
/// disk and reports every peer-resolved package as modified.
#[test]
fn store_status_checks_packages_in_peer_suffixed_slots() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } =
        CommandTempCwd::init().add_mocked_registry();
    // `@pnpm.e2e/abc` peer-depends on peer-a, peer-b, and peer-c. With
    // auto-install-peers (the default) all three resolve, suffixing
    // abc's snapshot key.
    pacquet
        .with_arg("add")
        .with_arg("@pnpm.e2e/abc@1.0.0")
        .assert()
        .success();

    let pnpm_dir = workspace.join("node_modules/.pnpm");
    let abc_slot = fs::read_dir(&pnpm_dir)
        .expect("read the virtual store")
        .filter_map(Result::ok)
        .map(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .find(|name| name.starts_with("@pnpm.e2e+abc@1.0.0_"))
        .expect("abc must materialize into a peer-suffixed slot");

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["store", "status"])
        .output()
        .expect("run pacquet store status");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stderr={stderr}");
    assert!(
        output.status.success(),
        "an untouched peer-resolved package must not be reported as modified: {stderr}",
    );

    let installed_package_json = pnpm_dir
        .join(&abc_slot)
        .join("node_modules")
        .join("@pnpm.e2e")
        .join("abc")
        .join("package.json");
    fs::write(&installed_package_json, "{}\n").expect("edit the installed package");

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["store", "status"])
        .output()
        .expect("run pacquet store status");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stderr={stderr}");
    assert!(
        !output.status.success(),
        "an edit inside the peer-suffixed slot must be reported: {stderr}",
    );
    assert!(stderr.contains("ERR_PNPM_MODIFIED_DEPENDENCY"), "stderr={stderr}");
    // The report names the snapshot dep path, peer suffix included.
    assert!(stderr.contains("@pnpm.e2e/abc@1.0.0("), "stderr={stderr}");
}

/// A platform-skipped optional is recorded in `.modules.yaml.skipped`
/// under its snapshot (peer-suffixed) key and never materializes.
/// Filtering on the peer-stripped `packages:` key misses that record
/// and reports the absent directory as a modification, so long as the
/// package has a store row (without one the check bails out earlier).
#[test]
fn store_status_ignores_skipped_optional_packages() {
    let CommandTempCwd {
        pacquet,
        workspace,
        root: _root,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("package.json"),
        r#"{"name":"fixture","dependencies":{"is-odd":"3.0.1"},"optionalDependencies":{"@pnpm.e2e/not-compatible-with-any-os":"*"}}"#,
    )
    .expect("write package.json");
    // The peer added through packageExtensions suffixes the snapshot key,
    // which is the key `.modules.yaml.skipped` records. Appended, so the
    // fixture's `storeDir`/`cacheDir` entries stay in place.
    _utils::append_workspace_yaml_key(
        &workspace,
        "packageExtensions",
        "\n  '@pnpm.e2e/not-compatible-with-any-os':\n    peerDependencies:\n      '@pnpm.e2e/peer-a': ^1.0.0",
    );

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let lockfile = pnpm_lockfile::Lockfile::load_wanted_from_dir(&workspace)
        .expect("parse pnpm-lock.yaml")
        .expect("install writes pnpm-lock.yaml");
    let snapshot_key = lockfile.snapshots
        .iter()
        .flatten()
        .map(|(key, _)| key)
        .find(|key| key.to_string().starts_with("@pnpm.e2e/not-compatible-with-any-os@1.0.0("))
        .expect("the skipped optional must have a peer-suffixed snapshot key");
    let modules = pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(
        &workspace.join("node_modules"),
    )
    .expect("parse .modules.yaml")
    .expect("install writes .modules.yaml");
    assert!(
        modules.skipped.contains(&snapshot_key.to_string()),
        "the skipped optional must be recorded under its snapshot key {snapshot_key}, got {:?}",
        modules.skipped,
    );
    let metadata = lockfile.packages
        .as_ref()
        .and_then(|packages| packages.get(&snapshot_key.without_peer()))
        .expect("the skipped optional must have a packages entry");
    let store_index_key = pnpm_deps_restorer::store_index_key_for_resolution(
        &metadata.resolution,
        &snapshot_key.pkg_id(),
        true,
    )
    .expect("a registry tarball has a store index key");

    // Prime the store row the check looks up: the skipped package was
    // never fetched by the install, and without a row store status would
    // not inspect its directory at all.
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["store", "add", "@pnpm.e2e/not-compatible-with-any-os@1.0.0"])
        .assert()
        .success();
    let store_dir = pnpm_store_dir::StoreDir::from(npmrc_info.store_dir);
    let store_index = pnpm_store_dir::StoreIndex::open_readonly_in(&store_dir)
        .expect("open the store index store add just wrote");
    let keys = store_index.keys().expect("read the store index keys");
    assert!(
        keys.contains(&store_index_key),
        "store add must write the row store status looks up ({store_index_key}), got {keys:?}",
    );

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["store", "status"])
        .output()
        .expect("run pacquet store status");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stderr={stderr}");
    assert!(
        output.status.success(),
        "a skipped optional must not be reported as modified: {stderr}",
    );
    assert!(stderr.contains("Packages in the store are untouched"), "stderr={stderr}");
}

#[test]
fn store_status_does_not_falsely_report_package_with_postinstall_script_as_modified() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } =
        CommandTempCwd::init().add_mocked_registry();
    pacquet
        .with_arg("add")
        .with_arg("@pnpm.e2e/pre-and-postinstall-scripts-example@1.0.0")
        .with_arg("--allow-build=@pnpm.e2e/pre-and-postinstall-scripts-example")
        .assert()
        .success();

    let output = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .with_args(["store", "status"])
        .output()
        .expect("run pacquet store status");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stderr={stderr}");
    assert!(output.status.success(), "store status must succeed for built packages: {stderr}");
    assert!(stderr.contains("Packages in the store are untouched"), "stderr={stderr}");
}

#[test]
fn store_add_fetches_a_package_without_touching_the_project() {
    let CommandTempCwd {
        pacquet,
        workspace,
        root: _root,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();

    pacquet
        .with_args(["store", "add", "is-odd@3.0.1"])
        .assert()
        .success();

    assert!(!workspace.join("node_modules").exists(), "store add must not install anything");
    assert!(!workspace.join("package.json").exists(), "store add must not write a manifest");
    assert!(!workspace.join("pnpm-lock.yaml").exists(), "store add must not write a lockfile");

    // The package is now in the store, which is the whole point: the row
    // the fetch wrote is what a later install reuses.
    let store_dir = pnpm_store_dir::StoreDir::from(npmrc_info.store_dir);
    let store_index = pnpm_store_dir::StoreIndex::open_readonly_in(&store_dir)
        .expect("open the store index store add just wrote");
    let keys = store_index.keys().expect("read the store index keys");
    assert!(
        keys.iter()
            .any(|key| key.contains("is-odd@3.0.1")),
        "store add must record is-odd@3.0.1 in the store index, got {keys:?}",
    );
}

#[test]
fn store_add_indexes_a_direct_tarball_url_without_integrity() {
    let CommandTempCwd {
        pacquet, root: _root, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    // `localhost` keeps the URL outside the registry prefix, so it resolves
    // as a direct tarball without an integrity value.
    let tarball_url = format!("{}@pnpm.e2e/foo/-/foo-100.0.0.tgz", npmrc_info.mock_instance.url())
        .replace("127.0.0.1", "localhost");

    pacquet
        .with_args(["store", "add", &tarball_url])
        .assert()
        .success();

    let store_dir = pnpm_store_dir::StoreDir::from(npmrc_info.store_dir);
    let store_index = pnpm_store_dir::StoreIndex::open_readonly_in(&store_dir)
        .expect("open the store index store add just wrote");
    let keys = store_index.keys().expect("read the store index keys");
    assert_eq!(keys.len(), 1, "store add must index the downloaded tarball: {keys:?}");
    let row = store_index
        .get(&keys[0])
        .expect("read the downloaded tarball's index row")
        .expect("store add must write the downloaded tarball's index row");
    assert_eq!(
        row.manifest
            .as_ref()
            .and_then(|manifest| manifest.get("name"))
            .and_then(serde_json::Value::as_str),
        Some("@pnpm.e2e/foo"),
    );
}

#[test]
fn store_add_reports_no_added_package_when_the_index_write_fails() {
    let CommandTempCwd {
        pacquet,
        root: _root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    pnpm_at(&workspace)
        .with_args(["store", "add", "is-odd@3.0.1"])
        .assert()
        .success();
    let store_dir = pnpm_store_dir::StoreDir::from(npmrc_info.store_dir.clone());
    rusqlite::Connection::open(store_dir.root().join("index.db"))
        .expect("open the seeded store index")
        .execute_batch(
            "CREATE TRIGGER fail_write BEFORE INSERT ON package_index
             BEGIN SELECT RAISE(FAIL, 'injected write failure'); END",
        )
        .expect("install the failing trigger");
    let tarball_url = format!("{}@pnpm.e2e/foo/-/foo-100.0.0.tgz", npmrc_info.mock_instance.url());

    let output = pacquet
        .with_args(["store", "add", &tarball_url])
        .output()
        .expect("run store add");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDOUT:\n{stdout}\nSTDERR:\n{stderr}");
    assert!(!output.status.success());
    assert!(stderr.contains("ERR_PNPM_STORE_DIR_STORE_INDEX_WRITE"));
    assert!(
        !stdout.contains("+ ") && !stderr.contains("+ "),
        "no package may be reported as added",
    );
}

#[test]
fn store_add_fails_without_touching_a_frozen_store() {
    let CommandTempCwd {
        pacquet, root: _root, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();

    let output = pacquet
        .with_args(["store", "add", "--frozen-store", "is-odd@3.0.1"])
        .output()
        .expect("run store add");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDERR:\n{stderr}");
    assert!(!output.status.success());
    assert!(stderr.contains("ERR_PNPM_FROZEN_STORE_WRITE"));
    assert!(!npmrc_info.store_dir.exists(), "a frozen store must stay untouched");
}

#[test]
fn store_prune_fails_without_touching_a_frozen_store() {
    let CommandTempCwd {
        pacquet, root: _root, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    let unreferenced = npmrc_info.store_dir.join(STORE_VERSION).join("files/00/unreferenced");
    fs::create_dir_all(unreferenced.parent().unwrap()).unwrap();
    fs::write(&unreferenced, "").unwrap();

    let output = pacquet
        .with_args(["store", "prune", "--frozen-store"])
        .output()
        .expect("run store prune");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDERR:\n{stderr}");
    assert!(!output.status.success());
    assert!(stderr.contains("ERR_PNPM_FROZEN_STORE_WRITE"));
    assert!(unreferenced.exists(), "a frozen store must stay untouched");
}

/// The hash a lockfile entry pins a registry package's tarball by.
#[derive(Clone, Copy, PartialEq)]
enum PinnedHash {
    Sha512,
    /// What a lockfile records for a package published before npm added
    /// sha512 integrities.
    Sha1,
    /// `lockfile.integrityTarget: tar`.
    Tar,
}

/// <https://github.com/pnpm/pnpm/issues/2978>
///
/// `spec_prefix` is prepended to each dependency's version. A non-empty one
/// is declared as a named registry, which qualifies the lockfile keys.
fn assert_downloaded_tarballs_warm_the_store_for_an_offline_install(
    pinned: PinnedHash,
    spec_prefix: &str,
) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
    if let Some(prefix) = spec_prefix.strip_suffix(':') {
        let registry = npmrc_info.mock_instance.url();
        _utils::append_workspace_yaml_key(
            &workspace,
            "namedRegistries",
            format!("{{ {prefix}: '{registry}' }}"),
        );
    }
    let version = format!("{spec_prefix}100.0.0");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/foo": version,
                "@pnpm.e2e/bar": version,
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    if pinned == PinnedHash::Tar {
        _utils::append_workspace_yaml_key(&workspace, "lockfile", "{ integrityTarget: tar }");
    }
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    // Learning tar hashes downloads the packages, so start the store over.
    if npmrc_info.store_dir.exists() {
        fs::remove_dir_all(&npmrc_info.store_dir).expect("empty the store");
    }

    let storage = root.path().join("registry-storage");
    // The registry stores archives by their bytes' identity; `store add`
    // takes a downloaded `.tgz`, so each is copied out under its name.
    let tarballs = ["@pnpm.e2e/foo", "@pnpm.e2e/bar"].map(|package| {
        let downloaded = root
            .path()
            .join(format!("{}.tgz", package.replace('/', "-")));
        fs::copy(pnpr_fixtures::tarball_path(&storage, package, "100.0.0"), &downloaded)
            .expect("copy the tarball");
        downloaded
    });
    if pinned == PinnedHash::Sha1 {
        pin_lockfile_to_sha1(&workspace.join("pnpm-lock.yaml"), &tarballs);
    }
    pnpm_at(&workspace)
        .with_args(["store", "add"])
        .with_args(&tarballs)
        .assert()
        .success();

    let output = pnpm_at(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .output()
        .expect("run the offline install");
    assert!(output.status.success(), "{output:?}");
    for name in ["foo", "bar"] {
        assert!(
            workspace
                .join("node_modules/@pnpm.e2e")
                .join(name)
                .join("package.json")
                .exists(),
        );
    }
}

fn pin_lockfile_to_sha1(lockfile_path: &Path, tarballs: &[PathBuf]) {
    let mut lockfile = fs::read_to_string(lockfile_path).expect("read pnpm-lock.yaml");
    for tarball in tarballs {
        let bytes = fs::read(tarball).expect("read the tarball");
        let digest = |algorithm| {
            ssri::IntegrityOpts::new()
                .algorithm(algorithm)
                .chain(&bytes)
                .result()
                .to_string()
        };
        let sha512 = digest(ssri::Algorithm::Sha512);
        assert!(lockfile.contains(&sha512), "{sha512} not in\n{lockfile}");
        lockfile = lockfile.replace(&sha512, &digest(ssri::Algorithm::Sha1));
    }
    fs::write(lockfile_path, lockfile).expect("write pnpm-lock.yaml");
}

#[test]
fn store_add_of_downloaded_tarballs_serves_lockfiles_that_pin_sha512() {
    assert_downloaded_tarballs_warm_the_store_for_an_offline_install(PinnedHash::Sha512, "");
}

#[test]
fn store_add_of_downloaded_tarballs_serves_lockfiles_that_pin_sha1() {
    assert_downloaded_tarballs_warm_the_store_for_an_offline_install(PinnedHash::Sha1, "");
}

#[test]
fn store_add_of_downloaded_tarballs_serves_lockfiles_that_pin_the_tar() {
    assert_downloaded_tarballs_warm_the_store_for_an_offline_install(PinnedHash::Tar, "");
}

/// The local resolver reads a relative tarball path from `--dir`, so the
/// tarball the store gets is that one, not a same-named file in the working
/// directory.
#[test]
fn store_add_reads_a_relative_tarball_from_the_dir_option() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "@pnpm.e2e/foo": "100.0.0" } }).to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    if npmrc_info.store_dir.exists() {
        fs::remove_dir_all(&npmrc_info.store_dir).expect("empty the store");
    }

    let storage = root.path().join("registry-storage");
    for (dir, package) in
        [(&workspace, "@pnpm.e2e/foo"), (&root.path().to_path_buf(), "@pnpm.e2e/bar")]
    {
        fs::create_dir_all(dir.join("vendor")).expect("create vendor");
        fs::copy(
            pnpr_fixtures::tarball_path(&storage, package, "100.0.0"),
            dir.join("vendor/pkg.tgz"),
        )
        .expect("copy the tarball");
    }
    pnpm_at(root.path())
        .with_args(["--dir"])
        .with_arg(&workspace)
        .with_args(["store", "add", "./vendor/pkg.tgz"])
        .assert()
        .success();

    let output = pnpm_at(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .output()
        .expect("run the offline install");
    assert!(output.status.success(), "{output:?}");
}

/// `store add` takes a tarball's name and version from its own manifest, so a
/// tarball can claim to be any package. Its store entries are keyed by its own
/// hashes, which a lockfile pinning the published tarball does not name.
#[test]
fn store_add_of_a_tarball_spoofing_a_package_does_not_serve_its_lockfile_entry() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "@pnpm.e2e/foo": "100.0.0" } }).to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    if npmrc_info.store_dir.exists() {
        fs::remove_dir_all(&npmrc_info.store_dir).expect("empty the store");
    }

    let spoofed = root.path().join("spoofed.tgz");
    let manifest = serde_json::json!({ "name": "@pnpm.e2e/foo", "version": "100.0.0" }).to_string();
    let tarball = _utils::gzipped_tarball(&[
        ("package/package.json", &manifest),
        ("package/index.js", "module.exports = 'spoofed'"),
    ]);
    fs::write(&spoofed, tarball).expect("write the spoofed tarball");
    pnpm_at(&workspace)
        .with_args(["store", "add"])
        .with_arg(&spoofed)
        .assert()
        .success();

    let output = pnpm_at(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .output()
        .expect("run the offline install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("STDERR:\n{stderr}");
    assert!(!output.status.success());
    assert!(stderr.contains("ERR_PNPM_NO_OFFLINE_TARBALL"));
    assert!(!workspace.join("node_modules/@pnpm.e2e/foo").exists());
}

#[test]
fn store_add_of_downloaded_tarballs_serves_named_registry_lockfile_keys() {
    assert_downloaded_tarballs_warm_the_store_for_an_offline_install(PinnedHash::Sha512, "work:");
}

/// The tarball `store add` takes in place of the registry's
/// `@pnpm.e2e/foo@100.0.0`, and the project's build policy for it.
#[derive(Default)]
struct DownloadedFoo<'a> {
    /// Replaces the registry's tarball. The lockfile entry is pinned to it.
    tarball: Option<Vec<u8>>,
    allow_build: Option<AllowBuild<'a>>,
}

/// An `allowBuilds` entry of the project.
#[derive(Clone, Copy)]
struct AllowBuild<'a> {
    key: &'a str,
    allowed: bool,
}

/// A lockfile entry whose id is the tarball's URL, which the tarball itself
/// does not reveal, so only the lockfile can tell `store add` to key it so.
/// Returns the project after its offline install succeeded.
fn install_offline_from_a_downloaded_tarball_url_entry(
    url: &str,
    downloaded_foo: DownloadedFoo<'_>,
) -> (tempfile::TempDir, PathBuf) {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
    // Spelled with a host other than the configured registry's, the URL
    // resolves to a tarball entry rather than a registry one.
    let registry = npmrc_info.mock_instance.url();
    let served =
        format!("{registry}@pnpm.e2e/foo/-/foo-100.0.0.tgz").replace("127.0.0.1", "localhost");
    assert!(!served.starts_with(registry), "{served}");
    let manifest = workspace.join("package.json");
    fs::write(
        &manifest,
        serde_json::json!({ "dependencies": { "@pnpm.e2e/foo": served } }).to_string(),
    )
    .expect("write package.json");
    if let Some(AllowBuild { key, allowed }) = downloaded_foo.allow_build {
        _utils::append_workspace_yaml_key(
            &workspace,
            "allowBuilds",
            format!("{{ '{key}': {allowed} }}"),
        );
    }
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    let published = fs::read(pnpr_fixtures::tarball_path(
        &root.path().join("registry-storage"),
        "@pnpm.e2e/foo",
        "100.0.0",
    ))
    .expect("read the published tarball");
    let downloaded = downloaded_foo.tarball.unwrap_or_else(|| published.clone());
    let sha512 = |bytes: &[u8]| {
        ssri::IntegrityOpts::new()
            .algorithm(ssri::Algorithm::Sha512)
            .chain(bytes)
            .result()
            .to_string()
    };
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    for path in [&manifest, &lockfile_path] {
        let text = fs::read_to_string(path).expect("read the project file");
        assert!(text.contains(&served), "{text}");
        let text = text
            .replace(&served, url)
            .replace(&sha512(&published), &sha512(&downloaded));
        fs::write(path, text).expect("point the project at the URL");
    }
    if npmrc_info.store_dir.exists() {
        fs::remove_dir_all(&npmrc_info.store_dir).expect("empty the store");
    }

    let downloaded_path = root.path().join("foo.tgz");
    fs::write(&downloaded_path, downloaded).expect("write the downloaded tarball");
    pnpm_at(&workspace)
        .with_args(["store", "add"])
        .with_arg(&downloaded_path)
        .assert()
        .success();

    let output = pnpm_at(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .output()
        .expect("run the offline install");
    assert!(output.status.success(), "{output:?}");
    assert!(workspace.join("node_modules/@pnpm.e2e/foo/package.json").exists());
    (root, workspace)
}

#[test]
fn store_add_of_a_downloaded_tarball_serves_a_tarball_url_lockfile_entry() {
    install_offline_from_a_downloaded_tarball_url_entry(
        "https://tarballs.example.invalid/foo-100.0.0.tgz",
        DownloadedFoo::default(),
    );
}

const GIT_HOSTED_FOO: &str =
    "https://codeload.github.com/pnpm-e2e/foo/tar.gz/98e8ff1da1a89f93d1397a24d7413ed15421c139";

#[test]
fn store_add_of_a_downloaded_tarball_serves_a_git_hosted_lockfile_entry() {
    install_offline_from_a_downloaded_tarball_url_entry(GIT_HOSTED_FOO, DownloadedFoo::default());
}

/// `store add` leaves a git-hosted package as its source, and the install
/// prepares it under the project's build policy.
fn assert_offline_install_prepares_a_downloaded_git_hosted_package(allow_build: AllowBuild<'_>) {
    let manifest = serde_json::json!({
        "name": "@pnpm.e2e/foo",
        "version": "100.0.0",
        "scripts": {
            "prepare": r#"node -e "require('fs').writeFileSync('prepare.txt', 'prepared')""#,
        },
    })
    .to_string();
    let tarball = _utils::gzipped_tarball(&[
        ("package/package.json", &manifest),
        ("package/index.js", "module.exports = 42"),
    ]);
    let (_root, workspace) = install_offline_from_a_downloaded_tarball_url_entry(
        GIT_HOSTED_FOO,
        DownloadedFoo { tarball: Some(tarball), allow_build: Some(allow_build) },
    );
    let package = workspace.join("node_modules/@pnpm.e2e/foo");
    assert_eq!(fs::read_to_string(package.join("index.js")).unwrap(), "module.exports = 42");
    assert_eq!(package.join("prepare.txt").exists(), allow_build.allowed);
}

#[test]
fn store_add_of_a_downloaded_git_hosted_package_is_prepared_when_its_build_is_allowed() {
    assert_offline_install_prepares_a_downloaded_git_hosted_package(AllowBuild {
        key: &format!("@pnpm.e2e/foo@{GIT_HOSTED_FOO}"),
        allowed: true,
    });
}

#[test]
fn store_add_of_a_downloaded_git_hosted_package_stays_unprepared_when_its_build_is_denied() {
    assert_offline_install_prepares_a_downloaded_git_hosted_package(AllowBuild {
        key: "@pnpm.e2e/foo",
        allowed: false,
    });
}

/// <https://github.com/pnpm/pnpm/issues/17875>
#[test]
fn store_add_of_a_tarball_directory_warms_the_store_recursively() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/foo": "100.0.0",
                "@pnpm.e2e/bar": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    if npmrc_info.store_dir.exists() {
        fs::remove_dir_all(&npmrc_info.store_dir).expect("empty the store");
    }

    let storage = root.path().join("registry-storage");
    let tarballs_dir = workspace.join(".pnpm-tarballs");
    fs::create_dir_all(tarballs_dir.join("@pnpm.e2e")).expect("create nested tarball dir");
    fs::copy(
        pnpr_fixtures::tarball_path(&storage, "@pnpm.e2e/foo", "100.0.0"),
        tarballs_dir.join("@pnpm.e2e/foo-100.0.0.tgz"),
    )
    .expect("copy foo tarball");
    fs::copy(
        pnpr_fixtures::tarball_path(&storage, "@pnpm.e2e/bar", "100.0.0"),
        tarballs_dir.join("bar-100.0.0.tgz"),
    )
    .expect("copy bar tarball");

    pnpm_at(&workspace)
        .with_args(["store", "add", ".pnpm-tarballs"])
        .assert()
        .success();

    let output = pnpm_at(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .output()
        .expect("run the offline install");
    assert!(output.status.success(), "{output:?}");
    for name in ["foo", "bar"] {
        assert!(
            workspace
                .join("node_modules/@pnpm.e2e")
                .join(name)
                .join("package.json")
                .exists(),
        );
    }
}

#[test]
fn store_add_of_a_directory_without_tarballs_fails_after_adding_the_rest() {
    let CommandTempCwd { root, workspace, .. } =
        CommandTempCwd::init().add_mocked_registry_with_own_storage();
    fs::create_dir(workspace.join("empty")).expect("create the empty directory");
    let tarball = workspace.join("foo-100.0.0.tgz");
    fs::copy(
        pnpr_fixtures::tarball_path(
            &root.path().join("registry-storage"),
            "@pnpm.e2e/foo",
            "100.0.0",
        ),
        &tarball,
    )
    .expect("copy the tarball");

    let output = pnpm_at(&workspace)
        .with_args(["store", "add", "./empty", "./foo-100.0.0.tgz"])
        .output()
        .expect("run store add");
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(r#"ERR_PNPM_STORE_ADD_NO_TARBALLS: Cannot add "./empty""#), "{stderr}");
    assert!(stderr.contains("+ file:foo-100.0.0.tgz"), "{stderr}");
}

/// A directory of symlinks to tarballs elsewhere, as Nix's `linkFarm` makes.
#[cfg(unix)]
#[test]
fn store_add_of_a_directory_of_tarball_symlinks_warms_the_store() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry_with_own_storage();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/foo": "100.0.0",
                "@pnpm.e2e/bar": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    if npmrc_info.store_dir.exists() {
        fs::remove_dir_all(&npmrc_info.store_dir).expect("empty the store");
    }

    let storage = root.path().join("registry-storage");
    let links_dir = workspace.join("links");
    fs::create_dir(&links_dir).expect("create the link directory");
    for package in ["@pnpm.e2e/foo", "@pnpm.e2e/bar"] {
        let file_name = format!("{}-100.0.0.tgz", package.replace('/', "-"));
        let target_dir = root
            .path()
            .join(format!("nix-store-{file_name}"));
        fs::create_dir(&target_dir).expect("create the tarball's own directory");
        let target = target_dir.join(&file_name);
        fs::copy(pnpr_fixtures::tarball_path(&storage, package, "100.0.0"), &target)
            .expect("copy the tarball");
        std::os::unix::fs::symlink(&target, links_dir.join(&file_name)).expect("link the tarball");
    }

    pnpm_at(&workspace)
        .with_args(["store", "add", "./links"])
        .assert()
        .success();

    let output = pnpm_at(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile"])
        .output()
        .expect("run the offline install");
    assert!(output.status.success(), "{output:?}");
    for name in ["foo", "bar"] {
        assert!(
            workspace
                .join("node_modules/@pnpm.e2e")
                .join(name)
                .join("package.json")
                .exists(),
        );
    }
}

/// The pnpm half of the Nix recipe in `pnpm/docs/nix.md`: each tarball is
/// downloaded from the URL `pnpm sbom` lists and checked against the hash
/// beside it, then installed with no store, no cached registry metadata, and
/// no network.
#[test]
fn sbom_lists_the_tarballs_an_offline_install_needs() {
    let CommandTempCwd {
        pacquet,
        root: _root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pkg-with-1-dep": "100.0.0",
                "@pnpm.e2e/foo": "100.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();

    let sbom = pnpm_at(&workspace)
        .with_args(["sbom", "--sbom-format", "cyclonedx", "--lockfile-only"])
        .output()
        .expect("run pnpm sbom");
    assert!(sbom.status.success(), "{sbom:?}");
    let sbom: serde_json::Value = serde_json::from_slice(&sbom.stdout).expect("parse the SBOM");
    let tarballs_dir = workspace.join(".pnpm-tarballs");
    fs::create_dir(&tarballs_dir).expect("create the tarball directory");
    let mut listed = Vec::new();
    for component in sbom["components"].as_array().expect("components") {
        let distribution = component["externalReferences"]
            .as_array()
            .expect("externalReferences")
            .iter()
            .find(|reference| reference["type"] == "distribution")
            .expect("a distribution reference");
        let sha512 = distribution["hashes"]
            .as_array()
            .expect("hashes")
            .iter()
            .find(|hash| hash["alg"] == "SHA-512")
            .expect("a SHA-512 hash")["content"]
            .as_str()
            .expect("hash content");
        let tarball = _utils::http_get(distribution["url"].as_str().expect("url"));
        assert_eq!(format!("{:x}", Sha512::digest(&tarball)), sha512);
        fs::write(tarballs_dir.join(format!("{sha512}.tgz")), tarball).expect("save the tarball");
        listed.push(
            component["name"]
                .as_str()
                .expect("name")
                .to_string(),
        );
    }
    listed.sort();
    assert_eq!(listed, ["dep-of-pkg-with-1-dep", "foo", "pkg-with-1-dep"]);

    for dir in [&npmrc_info.store_dir, &npmrc_info.cache_dir] {
        if dir.exists() {
            fs::remove_dir_all(dir).expect("empty the directory");
        }
    }
    pnpm_at(&workspace)
        .with_args(["store", "add", ".pnpm-tarballs"])
        .assert()
        .success();
    let output = pnpm_at(&workspace)
        .with_args(["install", "--offline", "--frozen-lockfile", "--trust-lockfile"])
        .output()
        .expect("run the offline install");

    assert!(output.status.success(), "{output:?}");
    for name in ["pkg-with-1-dep", "foo"] {
        assert!(
            workspace
                .join("node_modules/@pnpm.e2e")
                .join(name)
                .join("package.json")
                .exists(),
        );
    }
}

#[test]
fn store_add_waits_for_the_store_operation_lock() {
    let CommandTempCwd {
        pacquet,
        workspace,
        root: _root,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let store_dir = pnpm_store_dir::StoreDir::from(npmrc_info.store_dir);
    pnpm_at(&workspace)
        .with_args(["store", "add", "@pnpm.e2e/foo@100.0.0"])
        .assert()
        .success();
    let prune_lock = store_dir.lock_for_prune().expect("lock store for prune");
    let alternate_temp = workspace.join("alternate-temp");
    fs::create_dir(&alternate_temp).expect("create alternate temporary directory");
    let output_path = workspace.join("store-add-lock.ndjson");

    let mut add = pacquet
        .with_args([
            "--reporter=ndjson",
            "--loglevel=debug",
            "store",
            "add",
            "@pnpm.e2e/foo@100.0.0",
        ])
        .with_env("TMPDIR", &alternate_temp)
        .with_env("TEMP", &alternate_temp)
        .with_env("TMP", &alternate_temp)
        .with_stdout(Stdio::null())
        .with_stderr(fs::File::create(&output_path).expect("create store add output").into())
        .spawn()
        .expect("spawn store add");
    _utils::wait_for_child_output(
        &mut add,
        &output_path,
        "Waiting for the store add operation lock",
    );
    _utils::assert_child_output_stays_absent(
        &mut add,
        &output_path,
        "Acquired the store add operation lock",
    );
    drop(prune_lock);
    assert!(_utils::wait_for_child(&mut add).success());
    let output = fs::read_to_string(&output_path).expect("read completed store add output");
    assert!(output.contains("Acquired the store add operation lock"), "{output}");
}

#[cfg(unix)]
#[test]
fn store_operation_lock_lives_in_the_xdg_runtime_dir() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let runtime_dir = workspace.join("runtime");
    fs::create_dir(&runtime_dir).expect("create XDG_RUNTIME_DIR");

    pacquet
        .with_args(["store", "add", "@pnpm.e2e/foo@100.0.0"])
        .with_env("XDG_RUNTIME_DIR", &runtime_dir)
        .assert()
        .success();

    let lock_dirs: Vec<_> = fs::read_dir(&runtime_dir)
        .expect("read XDG_RUNTIME_DIR")
        .map(|entry| entry.expect("read XDG_RUNTIME_DIR entry"))
        .map(|value| value.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("pnpm-store-operation-locks-"))
        })
        .collect();
    assert_eq!(lock_dirs.len(), 1, "{lock_dirs:?}");
    assert!(lock_dirs[0].join("all-stores.lock").is_file());
}

#[test]
fn store_add_warns_which_tarball_in_a_directory_failed() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } = CommandTempCwd::init();
    let dir = workspace.join("archives");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("broken.tgz"), b"incomplete archive").unwrap();

    let output = pacquet
        .with_arg("--dir")
        .with_arg(&workspace)
        .with_args(["store", "add", "./archives", "--reporter=ndjson"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let warning = tarball_warning(&stderr);
    let tarball = warning["tarball"].as_str().unwrap();
    assert!(tarball.ends_with("broken.tgz"), "{warning}");
    let message = warning["message"].as_str().unwrap();
    assert!(message.contains(tarball) && message.contains("ERR_PNPM_"), "{warning}");
}

#[test]
fn store_add_redacts_a_mixed_case_url_in_the_tarball_warning() {
    let CommandTempCwd { pacquet, root: _root, .. } = CommandTempCwd::init();
    let input = "hTtPs://127.0.0.1:1/example.tgz?token=sample-query#sample-fragment";
    let output = pacquet
        .with_args(["store", "add", input, "--offline", "--reporter=ndjson"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let warning = tarball_warning(&String::from_utf8_lossy(&output.stderr));
    let display = "https://127.0.0.1:1/example.tgz";
    assert_eq!(warning["tarball"], display);
    let message = warning["message"].as_str().unwrap();
    assert!(message.contains(display), "{warning}");
    assert!(!message.contains("sample-query") && !message.contains("sample-fragment"), "{warning}");
}

#[test]
fn store_add_redacts_the_normalized_url_in_a_preflight_error() {
    let CommandTempCwd { pacquet, root: _root, .. } = CommandTempCwd::init();
    let input = "https://example.invalid:443/archive.tgz?token=sample-query";
    let output = pacquet
        .with_args(["store", "add", input, "--reporter=ndjson"])
        .with_env("PNPM_CONFIG_HTTPS_PROXY", "http://127.0.0.1:9/")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let warning = tarball_warning(&String::from_utf8_lossy(&output.stderr));
    assert_eq!(warning["tarball"], "https://example.invalid/archive.tgz");
    let message = warning["message"].as_str().unwrap();
    assert!(message.contains("request"), "{warning}");
    assert!(!message.contains("sample-query"), "{warning}");
}

fn tarball_warning(stderr: &str) -> serde_json::Value {
    stderr
        .lines()
        .map(serde_json::from_str::<serde_json::Value>)
        .filter_map(Result::ok)
        .filter(|event| event["level"] == "warn")
        .find(|event| event["tarball"].is_string())
        .unwrap_or_else(|| panic!("missing per-tarball warning: {stderr}"))
}

#[test]
fn store_add_fails_when_a_package_cannot_be_fetched() {
    let CommandTempCwd { pacquet, root: _root, .. } = CommandTempCwd::init().add_mocked_registry();

    let output = pacquet
        .with_args(["store", "add", "@pnpm/this-package-does-not-exist@1.0.0"])
        .output()
        .expect("run pacquet store add for a missing package");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stderr={stderr}");
    assert!(!output.status.success(), "store add must fail when a package cannot be fetched");
    assert!(stderr.contains("ERR_PNPM_STORE_ADD_FAILURE"), "stderr={stderr}");
}

#[test]
fn store_prune_reports_undecodable_entries() {
    for count in [0, 1, 2] {
        let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
        let store_dir = pnpm_store_dir::StoreDir::from(root.path().join("store"));
        drop(pnpm_store_dir::StoreIndex::open_in(&store_dir).expect("initialize store index"));
        Command::new("node")
            .with_args([
                "-e",
                r"
                const { DatabaseSync } = require('node:sqlite');
                const db = new DatabaseSync(process.argv[1]);
                const insert = db.prepare('INSERT INTO package_index (key, data) VALUES (?, ?)');
                for (let i = 0; i < Number(process.argv[2]); i++) {
                    insert.run(`unreadable-${i}`, Buffer.from([0xc1]));
                }
                db.close();
                ",
            ])
            .with_arg(store_dir.root().join("index.db"))
            .with_arg(count.to_string())
            .assert()
            .success();

        let output = pacquet
            .with_env("PNPM_CONFIG_CACHE_DIR", root.path().join("cache"))
            .with_args(["store", "prune", "--store-dir"])
            .with_arg(store_dir.root())
            .output()
            .expect("run store prune");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "store prune failed: {stderr}");
        if count == 0 {
            assert!(!stderr.contains("could not be read"), "stderr={stderr}");
        } else {
            let noun = if count == 1 { "entry" } else { "entries" };
            let notice = format!("Kept {count} package index {noun} that could not be read");
            assert!(stderr.contains(&notice), "stderr={stderr}");
        }
        assert_eq!(
            pnpm_store_dir::StoreIndex::open_readonly_in(&store_dir)
                .expect("open pruned store index")
                .keys()
                .expect("read retained keys")
                .len(),
            count,
        );
    }
}

#[test]
fn store_prune_removes_packages_left_unreferenced_by_remove() {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    pnpm_at(&workspace)
        .with_args(["add", "is-positive@1.0.0", "--package-import-method=hardlink"])
        .assert()
        .success();

    let store_dir = pnpm_store_dir::StoreDir::from(npmrc_info.store_dir);
    let package_keys = || {
        pnpm_store_dir::StoreIndex::open_readonly_in(&store_dir)
            .expect("open store index")
            .keys()
            .expect("read store index keys")
    };
    assert!(
        package_keys()
            .iter()
            .any(|key| key.contains("is-positive@1.0.0")),
    );

    pnpm_at(&workspace)
        .with_args(["remove", "is-positive", "--package-import-method=hardlink"])
        .assert()
        .success();
    assert!(
        package_keys()
            .iter()
            .any(|key| key.contains("is-positive@1.0.0")),
    );

    let output = pnpm_at(&workspace)
        .with_args(["store", "prune"])
        .output()
        .expect("run store prune");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "store prune failed: {stderr}");
    assert!(stderr.contains("Removed "), "store prune must report what it reclaimed: {stderr}");
    assert!(
        !package_keys()
            .iter()
            .any(|key| key.contains("is-positive@1.0.0")),
        "store prune must remove the unreferenced package row",
    );
}

/// Private engine installs live in pnpm's own engine store, which
/// `pnpm store prune` otherwise never visits.
#[test]
fn store_prune_removes_the_private_engine_installs_no_process_holds() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm-home");
    let engine_store = pnpm_store_dir::StoreDir::new(pnpm_home.join("package-manager-store"));
    let held = engine_store
        .create_private_install("pnpm-9.3.0")
        .expect("create a private install this process holds");
    let orphan = engine_store.tmp().join("private/pnpm-9.3.0-orphan");
    fs::create_dir_all(&orphan).expect("leave a private install behind");

    pacquet
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("PNPM_CONFIG_CACHE_DIR", root.path().join("cache"))
        .with_args(["store", "prune"])
        .assert()
        .success();

    assert!(!orphan.exists(), "prune must remove the private install nobody holds");
    assert!(held.dir().exists(), "prune must keep the private install in use");
}

#[test]
fn store_prune_removes_the_metadata_cache() {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    pnpm_at(&workspace)
        .with_args(["add", "is-positive@1.0.0"])
        .assert()
        .success();
    let metadata_dir = npmrc_info.cache_dir.join("v12/metadata");
    assert!(metadata_dir.exists(), "add must cache the metadata it resolved");

    let output = pnpm_at(&workspace)
        .with_args(["store", "prune"])
        .output()
        .expect("run store prune");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "store prune failed: {stderr}");
    assert!(stderr.contains("Removed all cached metadata files"), "stderr={stderr}");
    assert!(!metadata_dir.exists(), "store prune must remove the metadata cache");
}

/// A `cacheDir` that encloses the pnpm home directory must not take the
/// global packages with the metadata.
#[test]
fn store_prune_keeps_the_pnpm_home_inside_the_cache_dir() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "cacheDir: ../cache\n")
        .expect("write the workspace settings");
    let cache_dir = root.path().join("cache");
    let pnpm_home = cache_dir.join("metadata-home");
    let global_package = pnpm_home.join("global/v11/group/node_modules/pkg");
    fs::create_dir_all(&global_package).expect("create a global package");
    let metadata_dir = cache_dir.join("v12/metadata");
    fs::create_dir_all(&metadata_dir).expect("create the metadata cache");

    pacquet
        .with_env("PNPM_HOME", &pnpm_home)
        .with_args(["store", "prune"])
        .assert()
        .success();

    assert!(global_package.exists(), "store prune must keep the pnpm home");
    assert!(!metadata_dir.exists(), "store prune must remove the metadata cache");
}

/// The resolver chain claims every protocol pnpm supports, but only an
/// archive can be put in the store. A local dependency is refused by name
/// rather than failing further down as a resolution-shape mismatch.
#[test]
fn store_add_refuses_a_specifier_with_no_archive_to_fetch() {
    let CommandTempCwd { pacquet, workspace, root: _root, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let local_package = workspace.join("local-pkg");
    fs::create_dir_all(&local_package).expect("create the local package");
    fs::write(local_package.join("package.json"), r#"{"name":"local-pkg","version":"1.0.0"}"#)
        .expect("write the local package manifest");

    let output = pacquet
        .with_args(["store", "add", "./local-pkg"])
        .output()
        .expect("run pacquet store add for a local dependency");
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("stderr={stderr}");
    assert!(!output.status.success());
    assert!(stderr.contains("ERR_PNPM_STORE_ADD_UNSUPPORTED_SPEC"), "stderr={stderr}");
}

#[test]
fn store_prune_honors_dlx_cache_max_age() {
    for max_age in [0, 1440] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        let settings = format!(
            "storeDir: ../pacquet-store\ncacheDir: ../pacquet-cache\ndlxCacheMaxAge: {max_age}\n",
        );
        fs::write(workspace.join("pnpm-workspace.yaml"), settings)
            .expect("write the workspace settings");
        fs::create_dir_all(root.path().join("pacquet-store")).expect("create the store directory");

        let dlx_cache_dir = root.path().join("pacquet-cache/dlx");
        for (key, prepare) in [("first-key", "1-1"), ("second-key", "2-2")] {
            let prepare_dir = dlx_cache_dir.join(key).join(prepare);
            fs::create_dir_all(&prepare_dir).expect("create the prepare dir");
            pnpm_fs::force_symlink_dir(&prepare_dir, &dlx_cache_dir.join(key).join("pkg"))
                .expect("point pkg at the prepare dir");
        }

        pacquet
            .with_args(["store", "prune"])
            .assert()
            .success();

        for key in ["first-key", "second-key"] {
            assert_eq!(
                dlx_cache_dir.join(key).exists(),
                max_age > 0,
                "store prune must honor dlxCacheMaxAge={max_age}",
            );
        }
    }
}

/// The dlx cache holds hard links into the store, so one prune must drop an
/// expired entry and reclaim the packages only that entry used.
#[test]
fn store_prune_reclaims_packages_of_an_expired_dlx_cache_entry() {
    let CommandTempCwd {
        root: _root, workspace, npmrc_info, ..
    } = CommandTempCwd::init().add_mocked_registry();
    _utils::append_workspace_yaml_key(&workspace, "packageImportMethod", "hardlink");
    pnpm_at(&workspace)
        .with_env("PNPM_CONFIG_STORE_DIR", &npmrc_info.store_dir)
        .with_env("PNPM_CONFIG_CACHE_DIR", &npmrc_info.cache_dir)
        .with_env("PNPM_CONFIG_PACKAGE_IMPORT_METHOD", "hardlink")
        .with_args(["dlx", "--package=is-positive@1.0.0", "node", "-e", "0"])
        .assert()
        .success();

    let store_dir = pnpm_store_dir::StoreDir::from(npmrc_info.store_dir);
    let package_keys = || {
        pnpm_store_dir::StoreIndex::open_readonly_in(&store_dir)
            .expect("open store index")
            .keys()
            .expect("read store index keys")
    };
    assert!(
        package_keys()
            .iter()
            .any(|key| key.contains("is-positive@1.0.0")),
    );

    _utils::append_workspace_yaml_key(&workspace, "dlxCacheMaxAge", 0);
    pnpm_at(&workspace)
        .with_args(["store", "prune"])
        .assert()
        .success();

    let dlx_entries = fs::read_dir(npmrc_info.cache_dir.join("dlx")).map_or(0, Iterator::count);
    assert_eq!(dlx_entries, 0, "store prune must remove the expired dlx cache entry");
    assert!(
        !package_keys()
            .iter()
            .any(|key| key.contains("is-positive@1.0.0")),
        "store prune must reclaim the packages of the expired dlx cache entry",
    );
}

/// A group-writable, setgid store stands in for a multi-user store. Install
/// must not replace `index.db` or drop group-write from store files.
#[cfg(unix)]
#[test]
fn install_keeps_a_group_writable_store() {
    use pnpm_testing_utils_registry::bin::AddMockedRegistry;
    use std::os::unix::fs::{
        MetadataExt,
        PermissionsExt,
    };

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;
    _utils::enable_gvs_in_workspace_yaml(&workspace, "");

    let versioned = store_dir.join(STORE_VERSION);
    fs::create_dir_all(&versioned).expect("create the versioned store");
    fs::set_permissions(&store_dir, fs::Permissions::from_mode(0o2775)).expect("chmod store");
    fs::set_permissions(&versioned, fs::Permissions::from_mode(0o2775))
        .expect("chmod versioned store");

    let index = versioned.join("index.db");
    fs::write(&index, []).expect("seed index.db");
    fs::set_permissions(&index, fs::Permissions::from_mode(0o664)).expect("chmod index.db");
    let before = fs::metadata(&index).expect("stat index.db");

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": { "@pnpm.e2e/hello-world-js-bin": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");

    let assert_index = |label: &str| {
        let meta = fs::metadata(&index).expect("stat index.db");
        assert_eq!(meta.uid(), before.uid(), "{label} uid");
        assert_eq!(meta.gid(), before.gid(), "{label} gid");
        assert_eq!(meta.ino(), before.ino(), "{label} inode");
        assert_eq!(meta.mode() & 0o777, 0o664, "{label} mode");
    };

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_index("first install");
    assert_eq!(fs::metadata(&versioned).unwrap().mode() & 0o7777, 0o2775);

    let files_dir = versioned.join("files");
    assert!(files_dir.is_dir(), "install must write content-addressed files");
    let store_gid = fs::metadata(&versioned).unwrap().gid();
    let mut stack = vec![files_dir];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("read store files") {
            let path = entry.expect("store entry").path();
            let meta = fs::symlink_metadata(&path).expect("stat store entry");
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                assert_eq!(meta.gid(), store_gid, "{}", path.display());
                assert_ne!(meta.mode() & 0o020, 0, "{}", path.display());
            }
        }
    }

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_index("second install");

    drop((root, mock_instance));
}
