use super::{
    PreparePackageOptions,
    PreparedPackage,
    finish_package_prepare,
    package_requires_prepare,
    prepare_package,
    safe_join_path,
};
use crate::error::PreparePackageError;
use miette::Diagnostic;
use pnpm_executor::{
    LifecycleScriptError,
    ScriptExit,
};
use pnpm_reporter::SilentReporter;
use serde_json::json;
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{
        Arc,
        LazyLock,
        Mutex,
    },
};
use tempfile::tempdir;

/// A single process-wide empty env map shared across every test
/// invocation.
fn empty_env() -> &'static HashMap<String, String> {
    static EMPTY_ENV: LazyLock<HashMap<String, String>> = LazyLock::new(HashMap::new);
    &EMPTY_ENV
}

fn write_manifest(dir: &Path, manifest: &serde_json::Value) {
    fs::write(dir.join("package.json"), serde_json::to_string(manifest).unwrap()).unwrap();
}

fn opts<'a>() -> PreparePackageOptions<'a> {
    opts_with_policy(false, false)
}

fn opts_allowing_builds<'a>() -> PreparePackageOptions<'a> {
    opts_with_policy(true, false)
}

fn opts_ignoring_scripts<'a>() -> PreparePackageOptions<'a> {
    opts_with_policy(true, true)
}

fn opts_with_policy<'a>(allow_builds: bool, ignore_scripts: bool) -> PreparePackageOptions<'a> {
    static EMPTY_BIN_PATHS: &[std::path::PathBuf] = &[];
    PreparePackageOptions {
        scripts: crate::PrepareScriptOptions {
            ignore: ignore_scripts,
            unsafe_perm: true,
            user_agent: None,
            shell: None,
            node_execpath: None,
            npm_execpath: None,
            running_pnpm: crate::RunningPnpm::default(),
        },
        allow_build: Box::new(move |_dep_path| allow_builds.then_some(true)),
        pkg_resolution_id: "https://example.com/x.tgz",

        extra_bin_paths: EMPTY_BIN_PATHS,
        extra_env: empty_env(),
    }
}

fn opts_allow_registry_artifacts_only<'a>() -> PreparePackageOptions<'a> {
    static EMPTY_BIN_PATHS: &[std::path::PathBuf] = &[];
    PreparePackageOptions {
        scripts: crate::PrepareScriptOptions {
            ignore: false,
            unsafe_perm: true,
            user_agent: None,
            shell: None,
            node_execpath: None,
            npm_execpath: None,
            running_pnpm: crate::RunningPnpm::default(),
        },
        allow_build: Box::new(move |dep_path| (!dep_path.contains("://")).then_some(true)),
        pkg_resolution_id: "https://example.com/x.tgz",

        extra_bin_paths: EMPTY_BIN_PATHS,
        extra_env: empty_env(),
    }
}

fn opts_allow_dep_path<'a>(
    dep_path: &'a str,
    pkg_resolution_id: &'a str,
) -> PreparePackageOptions<'a> {
    static EMPTY_BIN_PATHS: &[std::path::PathBuf] = &[];
    PreparePackageOptions {
        scripts: crate::PrepareScriptOptions {
            ignore: false,
            unsafe_perm: true,
            user_agent: None,
            shell: None,
            node_execpath: None,
            npm_execpath: None,
            running_pnpm: crate::RunningPnpm::default(),
        },
        allow_build: Box::new(move |actual_dep_path| (actual_dep_path == dep_path).then_some(true)),
        pkg_resolution_id,

        extra_bin_paths: EMPTY_BIN_PATHS,
        extra_env: empty_env(),
    }
}

#[test]
fn package_requires_prepare_false_for_empty_scripts() {
    let dir = tempdir().unwrap();
    let manifest = json!({ "name": "x", "version": "0.0.0" });
    assert!(!package_requires_prepare(&manifest, dir.path()));
}

#[test]
fn package_requires_prepare_true_for_non_empty_prepare() {
    let dir = tempdir().unwrap();
    let manifest = json!({
        "name": "x", "version": "0.0.0",
        "scripts": { "prepare": "tsc" },
    });
    assert!(package_requires_prepare(&manifest, dir.path()));
}

#[test]
fn package_requires_prepare_false_when_main_exists_and_prepare_absent() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("index.js"), "").unwrap();
    let manifest = json!({
        "name": "x", "version": "0.0.0",
        "scripts": { "prepublish": "true" },
    });
    assert!(!package_requires_prepare(&manifest, dir.path()));
}

#[test]
fn package_requires_prepare_true_when_main_missing_and_prepublish_set() {
    let dir = tempdir().unwrap();
    // `main` defaults to `index.js`; create no file so it's missing.
    let manifest = json!({
        "name": "x", "version": "0.0.0",
        "scripts": { "prepack": "rollup -c" },
    });
    assert!(package_requires_prepare(&manifest, dir.path()));
}

#[test]
fn prepare_returns_should_be_built_false_when_no_manifest() {
    let dir = tempdir().unwrap();
    let received = prepare_package::<SilentReporter>(&opts(), dir.path(), None).unwrap();
    assert!(!received.should_be_built);
    assert_eq!(received.pkg_dir, dir.path());
}

#[test]
fn prepare_returns_should_be_built_false_when_manifest_has_no_scripts() {
    let dir = tempdir().unwrap();
    write_manifest(dir.path(), &json!({ "name": "x", "version": "0.0.0" }));

    let PreparedPackage { pkg_dir, should_be_built, .. } =
        prepare_package::<SilentReporter>(&opts(), dir.path(), None).unwrap();
    assert!(!should_be_built);
    assert_eq!(pkg_dir, dir.path());
}

#[test]
fn prepare_runs_scripts_from_alternate_manifests() {
    for (filename, manifest) in [
        (
            "package.yaml",
            "name: alternate-build\nversion: 1.0.0\nscripts:\n  prepare: node -e \"require('fs').writeFileSync('prepared.txt','prepared')\"\n",
        ),
        (
            "package.json5",
            r#"{ name: 'alternate-build', version: '1.0.0', scripts: { prepare: "node -e \"require('fs').writeFileSync('prepared.txt','prepared')\"" } }"#,
        ),
    ] {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join(filename), manifest).unwrap();

        let result =
            prepare_package::<SilentReporter>(&opts_allowing_builds(), dir.path(), None).unwrap();

        assert!(result.should_be_built, "{filename} scripts should require preparation");
        assert!(!result.ignored_build);
        assert_eq!(fs::read_to_string(dir.path().join("prepared.txt")).unwrap(), "prepared");
        assert!(!dir.path().join("package.json").exists());
    }
}

#[test]
fn prepare_error_is_preserved_when_temporary_manifest_cleanup_fails() {
    let preparation = Err(PreparePackageError::LifecycleFailed {
        source: LifecycleScriptError::ScriptFailed {
            dep_path: "package@1.0.0".to_string(),
            stage: "prepare".to_string(),
            script: "exit 1".to_string(),
            status: ScriptExit::Emulated(1),
        },
    });
    let cleanup = Err(PreparePackageError::Io(std::io::Error::other("cleanup failed")));

    let result = finish_package_prepare(preparation, cleanup);

    assert!(matches!(result, Err(PreparePackageError::LifecycleFailed { .. })));
}

#[test]
fn temporary_manifest_cleanup_error_is_returned_after_successful_prepare() {
    let cleanup = Err(PreparePackageError::Io(std::io::Error::other("cleanup failed")));

    let result = finish_package_prepare(Ok(()), cleanup);

    assert!(
        matches!(result, Err(PreparePackageError::Io(error)) if error.to_string() == "cleanup failed"),
    );
}

#[test]
fn prepare_keeps_package_json_created_by_a_script() {
    let dir = tempdir().unwrap();
    fs::write(
        dir.path().join("package.yaml"),
        "name: alternate-build\nversion: 1.0.0\nscripts:\n  prepare: node -e \"const fs=require('fs'); fs.writeFileSync('built.json', JSON.stringify({name:'built-package',version:'1.0.0'})); fs.unlinkSync('package.json'); fs.renameSync('built.json','package.json')\"\n",
    )
    .unwrap();

    prepare_package::<SilentReporter>(&opts_allowing_builds(), dir.path(), None).unwrap();

    let generated_manifest = fs::read(dir.path().join("package.json")).unwrap();
    let generated_manifest: serde_json::Value =
        serde_json::from_slice(&generated_manifest).unwrap();
    assert_eq!(generated_manifest["name"], "built-package");
}

#[test]
fn prepare_ignore_scripts_short_circuits_without_spawn() {
    // The script body would fail if it actually ran, so observing
    // success proves we short-circuited before spawning.
    let dir = tempdir().unwrap();
    write_manifest(
        dir.path(),
        &json!({
            "name": "x", "version": "0.0.0",
            "scripts": { "prepare": "exit 1" },
        }),
    );

    let PreparedPackage { should_be_built, .. } =
        prepare_package::<SilentReporter>(&opts_ignoring_scripts(), dir.path(), None).unwrap();
    assert!(should_be_built, "ignore_scripts still reports should_be_built");
}

#[test]
fn prepare_rejects_when_build_is_undecided() {
    let dir = tempdir().unwrap();
    write_manifest(
        dir.path(),
        &json!({
            "name": "naughty", "version": "1.0.0",
            "scripts": { "prepare": "tsc" },
        }),
    );

    let err = prepare_package::<SilentReporter>(&opts(), dir.path(), None).unwrap_err();
    match err {
        PreparePackageError::NotAllowed { name, version, .. } => {
            assert_eq!(name, "naughty");
            assert_eq!(version, "1.0.0");
        }
        other => panic!("expected NotAllowed, got {other:?}"),
    }
}

#[test]
fn prepare_rejection_suggests_the_permissions_key_the_gate_checked() {
    // The bare package name cannot approve a git artifact, so an example
    // built from it sends the reader in a circle: they add the entry the
    // error asked for and the next install fails the same way.
    let dir = tempdir().unwrap();
    write_manifest(
        dir.path(),
        &json!({
            "name": "@example/tool", "version": "1.0.0",
            "scripts": { "prepare": "tsc" },
        }),
    );
    let checked = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorder = Arc::clone(&checked);
    let mut opts = opts();
    opts.pkg_resolution_id =
        "git+https://git@github.com:example/tools.git#0123456789abcdef&path:packages/tool";
    opts.allow_build = Box::new(move |dep_path| {
        recorder
            .lock()
            .unwrap()
            .push(dep_path.to_string());
        None
    });

    let err = prepare_package::<SilentReporter>(&opts, dir.path(), None).unwrap_err();
    let help = err
        .help()
        .expect("NotAllowed carries a help message")
        .to_string();
    let checked = checked.lock().unwrap();
    let [gated_key] = checked.as_slice() else {
        panic!("expected exactly one allowBuild check, got {checked:?}");
    };
    assert!(
        help.contains("permissions:")
            && help.contains(&format!("  \"{gated_key}\":\n    build: true")),
        "the help must quote the key the gate checked ({gated_key}), got: {help}",
    );
}

#[test]
fn prepare_rejection_keeps_resolution_id_credentials_out_of_the_diagnostic() {
    // The suggested key is built from the resolution id, which for a
    // private repository can carry the credentials git authenticated
    // with. Rendering it puts them on a terminal and into CI logs.
    let dir = tempdir().unwrap();
    write_manifest(
        dir.path(),
        &json!({
            "name": "naughty", "version": "1.0.0",
            "scripts": { "prepare": "tsc" },
        }),
    );
    let mut opts = opts();
    for (resolution_id, hidden) in [
        ("git+https://user:example-password@example.test/repo.git#commit", "example-password"),
        ("git+https://example.test/repo.git?token=example-token#commit", "example-token"),
        ("git+ssh://custom-account@example.test/repo.git#commit", "custom-account"),
        ("git+https://example.test/repo.git?view=stable#commit", "view=stable"),
    ] {
        opts.pkg_resolution_id = resolution_id;
        let err = prepare_package::<SilentReporter>(&opts, dir.path(), None).unwrap_err();
        let rendered = format!("{err}{}", err.help().expect("NotAllowed carries a help message"));
        assert!(!rendered.contains(hidden), "{rendered}");
        assert!(rendered.contains("<package-name>@<resolved-source>"), "{rendered}");
        assert!(!rendered.contains("permissions:"), "{rendered}");
    }
}

#[test]
fn prepare_rejects_untrusted_manifest_identity() {
    let dir = tempdir().unwrap();
    write_manifest(
        dir.path(),
        &json!({
            "name": "naughty", "version": "1.0.0",
            "scripts": { "prepare": "tsc" },
        }),
    );

    let err =
        prepare_package::<SilentReporter>(&opts_allow_registry_artifacts_only(), dir.path(), None)
            .unwrap_err();
    match err {
        PreparePackageError::NotAllowed { name, version, .. } => {
            assert_eq!(name, "naughty");
            assert_eq!(version, "1.0.0");
        }
        other => panic!("expected NotAllowed, got {other:?}"),
    }
}

#[test]
fn prepare_allows_untrusted_manifest_identity_by_dep_path() {
    let dir = tempdir().unwrap();
    write_manifest(
        dir.path(),
        &json!({
            "name": "trusted-name",
            "version": "1.0.0",
            "scripts": { "prepack": r#"node -e "require('fs').writeFileSync('built.txt', 'ok')""# },
        }),
    );

    // The policy sees `<manifest name>@<resolution id>` (the key a
    // lockfile would record) not the bare resolution id.
    let pkg_resolution_id = "git+https://example.com/org/repo.git#abc123";
    let dep_path = format!("trusted-name@{pkg_resolution_id}");
    let result = prepare_package::<SilentReporter>(
        &opts_allow_dep_path(&dep_path, pkg_resolution_id),
        dir.path(),
        None,
    )
    .expect("depPath-specific allow should permit prepare");

    assert!(result.should_be_built);
    assert!(dir.path().join("built.txt").exists());
}

#[test]
fn safe_join_path_rejects_escapes() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let err = safe_join_path(root, Some("../escape")).unwrap_err();
    assert!(matches!(err, PreparePackageError::InvalidPath { .. }));
}

#[test]
fn safe_join_path_rejects_missing_sub_dir() {
    let dir = tempdir().unwrap();
    let err = safe_join_path(dir.path(), Some("does/not/exist")).unwrap_err();
    assert!(matches!(err, PreparePackageError::InvalidPath { .. }));
}

/// A resolution's `path` keeps the leading slash of the
/// `#path:/packages/foo` specifier it came from, and that slash is
/// rooted at the repo, not the filesystem.
#[test]
fn safe_join_path_treats_a_leading_slash_as_repo_relative() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("packages/foo")).unwrap();

    let joined = safe_join_path(root, Some("/packages/foo")).expect("repo-rooted sub-directory");
    assert_eq!(joined, root.join("packages/foo"));
}

/// Stripping the leading slash must not open a way out of the checkout.
#[test]
fn safe_join_path_rejects_an_escape_behind_a_leading_slash() {
    let dir = tempdir().unwrap();
    let err = safe_join_path(dir.path(), Some("/../escape")).unwrap_err();
    assert!(matches!(err, PreparePackageError::InvalidPath { .. }));
}

#[cfg(unix)]
#[test]
fn safe_join_path_rejects_symlink_escape() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let outside = tempdir().unwrap();
    let outside_sub = outside.path().join("sub");
    std::fs::create_dir_all(&outside_sub).unwrap();

    let symlink = root.join("external_link");
    std::os::unix::fs::symlink(outside.path(), &symlink).unwrap();

    let err = safe_join_path(root, Some("external_link/sub")).unwrap_err();
    assert!(matches!(err, PreparePackageError::InvalidPath { .. }));
}

#[test]
fn safe_join_path_accepts_empty_sub_dir() {
    let dir = tempdir().unwrap();
    let received = safe_join_path(dir.path(), None).unwrap();
    let canonical_root = dir.path().canonicalize().unwrap();
    let canonical_received = received.canonicalize().unwrap();
    assert_eq!(canonical_received, canonical_root);
}

#[test]
fn explicitly_denied_preparation_keeps_source_without_running_scripts() {
    let dir = tempdir().unwrap();
    write_manifest(
        dir.path(),
        &json!({
            "name": "denied-build", "version": "1.0.0",
            "scripts": { "prepare": "exit 1", "preinstall": "exit 1", "postinstall": "exit 1" },
        }),
    );
    fs::write(dir.path().join("index.js"), "module.exports = 42").unwrap();
    let mut options = opts();
    options.allow_build = Box::new(|_| Some(false));
    let result = prepare_package::<SilentReporter>(&options, dir.path(), None).unwrap();
    dbg!(&result);
    assert!(result.should_be_built);
    assert!(result.ignored_build);
    assert_eq!(fs::read_to_string(result.pkg_dir.join("index.js")).unwrap(), "module.exports = 42");
}

#[test]
fn prepare_scripts_run_with_strict_dep_builds_off() {
    let dir = tempdir().unwrap();
    write_manifest(
        dir.path(),
        &json!({
            "name": "records-strict-dep-builds", "version": "1.0.0",
            "scripts": {
                "prepare": r#"node -e "require('fs').writeFileSync('strict-dep-builds.txt', String(process.env.pnpm_config_strict_dep_builds))""#,
            },
        }),
    );
    let result =
        prepare_package::<SilentReporter>(&opts_allowing_builds(), dir.path(), None).unwrap();
    dbg!(&result);
    assert_eq!(fs::read_to_string(result.pkg_dir.join("strict-dep-builds.txt")).unwrap(), "false");
}

#[test]
fn prepare_scripts_run_with_the_install_pm_on_fail() {
    let dir = tempdir().unwrap();
    write_manifest(
        dir.path(),
        &json!({
            "name": "records-pm-on-fail", "version": "1.0.0",
            "scripts": {
                "prepare": r#"node -e "require('fs').writeFileSync('pm-on-fail.txt', String(process.env.pnpm_config_pm_on_fail))""#,
            },
        }),
    );
    let mut options = opts_allowing_builds();
    options.scripts.running_pnpm.pm_on_fail = Some("ignore");
    let result = prepare_package::<SilentReporter>(&options, dir.path(), None).unwrap();
    dbg!(&result);
    assert_eq!(fs::read_to_string(result.pkg_dir.join("pm-on-fail.txt")).unwrap(), "ignore");
}

/// A pnpm pin is left to the running pnpm when `pmOnFail` is not
/// `download`. The stand-in pnpm records the command it was given, which
/// only happens if the build's `pnpm` reaches it.
#[cfg(unix)]
#[test]
fn a_pinned_pnpm_is_prepared_by_the_running_pnpm_unless_pm_on_fail_is_download() {
    use std::os::unix::fs::PermissionsExt;

    let bin_dir = tempdir().unwrap();
    let running_pnpm = bin_dir.path().join("pnpm");
    fs::write(&running_pnpm, "#!/bin/sh\necho \"$@\" > ran-running-pnpm.txt\n").unwrap();
    fs::set_permissions(&running_pnpm, fs::Permissions::from_mode(0o755)).unwrap();

    let dir = tempdir().unwrap();
    write_manifest(
        dir.path(),
        &json!({
            "name": "pins-pnpm", "version": "1.0.0",
            "packageManager": "pnpm@9.0.0",
            "scripts": { "prepare": "exit 0" },
        }),
    );
    let mut options = opts_allowing_builds();
    options.scripts.running_pnpm.execpath = Some(&running_pnpm);
    options.scripts.running_pnpm.pm_on_fail = Some("ignore");
    let result = prepare_package::<SilentReporter>(&options, dir.path(), None).unwrap();
    dbg!(&result);
    assert_eq!(
        fs::read_to_string(result.pkg_dir.join("ran-running-pnpm.txt")).unwrap(),
        "install\n",
    );
}
