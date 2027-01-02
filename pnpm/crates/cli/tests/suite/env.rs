//! `pnpm env`: the deprecated Node.js front end to `pnpm runtime`.
//!
//! Only the paths that stop before the network are covered here; `env use`
//! and `env list` reach the Node.js mirror, which the mocked registry does
//! not serve.

use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;

struct EnvOutput {
    succeeded: bool,
    /// `env` is not one of pnpm's stderr-reporter commands, so its reporter
    /// output lands here while the miette error goes to stderr.
    stdout: String,
    stderr: String,
}

fn run_env(args: &[&str]) -> EnvOutput {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let output = pacquet
        .with_env("PNPM_HOME", root.path().join("pnpm_home"))
        .with_args(args)
        .output()
        .unwrap_or_else(|error| panic!("run pacquet env {args:?}: {error}"));
    let outcome = EnvOutput {
        succeeded: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    };
    eprintln!("{args:?} stdout={} stderr={}", outcome.stdout, outcome.stderr);
    drop(root);
    outcome
}

fn prepend_to_path(dir: &std::path::Path) -> std::ffi::OsString {
    let mut paths = vec![dir.to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).expect("join PATH")
}

#[test]
fn a_bare_env_asks_for_a_subcommand() {
    let output = run_env(&["env"]);
    assert!(!output.succeeded);
    assert!(output.stderr.contains("ERR_PNPM_ENV_NO_SUBCOMMAND"), "{}", output.stderr);
}

#[test]
fn an_unknown_subcommand_is_rejected() {
    let output = run_env(&["env", "install"]);
    assert!(!output.succeeded);
    assert!(output.stderr.contains("ERR_PNPM_ENV_UNKNOWN_SUBCOMMAND"), "{}", output.stderr);
}

/// pnpm warns before it validates, so the deprecation notice reaches a user
/// whose invocation is about to be rejected for another reason.
#[test]
fn use_without_global_is_refused_after_the_deprecation_warning() {
    let output = run_env(&["env", "use", "24"]);
    assert!(!output.succeeded);
    assert!(output.stderr.contains("ERR_PNPM_NOT_IMPLEMENTED_YET"), "{}", output.stderr);
    assert!(output.stdout.contains(r#""pnpm env use" is deprecated"#), "{}", output.stdout);
}

#[test]
fn remove_without_global_is_refused_after_the_deprecation_warning() {
    let output = run_env(&["env", "remove", "24"]);
    assert!(!output.succeeded);
    assert!(output.stderr.contains("ERR_PNPM_NOT_IMPLEMENTED_YET"), "{}", output.stderr);
    assert!(output.stdout.contains(r#""pnpm env remove" is deprecated"#), "{}", output.stdout);
}

#[test]
fn rm_without_global_is_refused_after_the_deprecation_warning() {
    let output = run_env(&["env", "rm", "24"]);
    assert!(!output.succeeded);
    assert!(output.stderr.contains("ERR_PNPM_NOT_IMPLEMENTED_YET"), "{}", output.stderr);
    assert!(output.stdout.contains(r#""pnpm env remove" is deprecated"#), "{}", output.stdout);
}

/// A pnpm installed by another tool has a home directory, and the Node
/// copies it downloaded live there, but its bin directory is not on `PATH`.
#[test]
fn remove_deletes_a_managed_node_when_the_global_bin_is_not_on_path() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm_home");
    let nodejs_dir = pnpm_home.join("nodejs");
    std::fs::create_dir_all(nodejs_dir.join("22.5.0")).unwrap();
    std::fs::create_dir_all(nodejs_dir.join("20.0.0")).unwrap();

    let output = pacquet
        .with_env("PNPM_HOME", &pnpm_home)
        .with_args(["env", "remove", "--global", "22.5.0"])
        .output()
        .expect("run pacquet env remove");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr={stderr}");
    assert!(!nodejs_dir.join("22.5.0").exists());
    assert!(nodejs_dir.join("20.0.0").exists());
}

#[test]
fn use_warns_and_continues_when_the_global_bin_is_not_on_path() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let mut server = mockito::Server::new();
    let version = "24.0.0-rc.4";
    let _mocks = crate::install_runtimes::mock_node_release(&mut server, version);

    let config_dir = root.path().join("config").join("pnpm");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(
        config_dir.join("config.yaml"),
        format!(
            "storeDir: {}\ncacheDir: {}\nnodeDownloadMirrors:\n  release: '{}/'\n  rc: '{}/'\n",
            root.path().join("store").display(),
            root.path().join("cache").display(),
            server.url(),
            server.url(),
        ),
    )
    .unwrap();
    std::fs::write(workspace.join("package.json"), "{}").unwrap();

    let pnpm_home = root.path().join("pnpm_home");
    let output = pacquet
        .without_env("PNPM_AUTO_SETUP")
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("XDG_STATE_HOME", root.path().join("state"))
        .with_env("XDG_CONFIG_HOME", root.path().join("config"))
        .with_args(["env", "use", "--global", version])
        .output()
        .expect("run pacquet env use");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stdout={stdout}\nstderr={stderr}");
    assert!(stdout.contains("The configured global bin directory"), "{stdout}");
    let global_bin_dir = pnpm_home
        .join("bin")
        .display()
        .to_string();
    assert!(stdout.contains(&global_bin_dir), "{stdout}");
    assert!(!stderr.contains("ERR_PNPM_GLOBAL_BIN_DIR_NOT_IN_PATH"), "{stderr}");
    let node_shim = pnpm_cmd_shim::native_shim_executable_path(&pnpm_home.join("bin"), "node");
    assert!(node_shim.is_file(), "node shim was not linked at {}", node_shim.display());
    let pnpm_cmd_shim::ShimTarget::Installed(target) =
        pnpm_cmd_shim::read_native_shim_target(&pnpm_home.join("bin"), "node")
            .expect("read node shim target")
            .expect("node shim target exists")
    else {
        panic!("node shim does not point to the installed runtime");
    };
    let target = target.canonicalize().expect("canonicalize runtime target");
    assert!(target.is_file(), "runtime target does not exist: {}", target.display());
    assert!(
        target.starts_with(
            root.path()
                .canonicalize()
                .expect("canonicalize test root")
        ),
        "runtime target {} is outside the test root",
        target.display(),
    );
}

#[cfg(unix)]
#[test]
fn remove_cleans_up_dangling_node_link() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm_home");
    let global_bin = pnpm_home.join("bin");
    std::fs::create_dir_all(&global_bin).unwrap();

    let dangling_target = pnpm_home.join("nodejs/18.12.1/bin/node");
    let bin_node = global_bin.join("node");
    std::os::unix::fs::symlink(&dangling_target, &bin_node).unwrap();
    assert!(bin_node.is_symlink());
    assert!(!bin_node.exists());

    let output = pacquet
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("PATH", prepend_to_path(&global_bin))
        .with_args(["--global", "env", "rm", "18.12"])
        .output()
        .expect("run pacquet env rm");

    assert!(output.status.success(), "stderr={}", String::from_utf8_lossy(&output.stderr));
    assert!(!bin_node.is_symlink());
    assert!(!bin_node.exists());
}

#[cfg(unix)]
#[test]
fn remove_multiple_versions() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm_home");
    let global_bin = pnpm_home.join("bin");
    let nodejs_dir = pnpm_home.join("nodejs");
    std::fs::create_dir_all(&global_bin).unwrap();
    std::fs::create_dir_all(nodejs_dir.join("14.0.0")).unwrap();
    std::fs::create_dir_all(nodejs_dir.join("16.2.3")).unwrap();

    let output = pacquet
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("PATH", prepend_to_path(&global_bin))
        .with_args(["--global", "env", "rm", "14.0.0", "16.2.3"])
        .output()
        .expect("run pacquet env rm");

    assert!(output.status.success(), "stderr={}", String::from_utf8_lossy(&output.stderr));
    assert!(!nodejs_dir.join("14.0.0").exists());
    assert!(!nodejs_dir.join("16.2.3").exists());
}

#[cfg(unix)]
#[test]
fn remove_does_not_delete_prefix_unrelated_versions() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm_home");
    let global_bin = pnpm_home.join("bin");
    let nodejs_dir = pnpm_home.join("nodejs");
    std::fs::create_dir_all(&global_bin).unwrap();
    std::fs::create_dir_all(nodejs_dir.join("20.8.0")).unwrap();
    std::fs::create_dir_all(nodejs_dir.join("22.0.0")).unwrap();

    let output = pacquet
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("PATH", prepend_to_path(&global_bin))
        .with_args(["--global", "env", "rm", "2"])
        .output()
        .expect("run pacquet env rm");

    assert!(!output.status.success());
    assert!(nodejs_dir.join("20.8.0").exists());
    assert!(nodejs_dir.join("22.0.0").exists());
}

#[test]
fn remove_cleans_up_windows_cmd_shims_without_symlink() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm_home");
    let global_bin = pnpm_home.join("bin");
    let nodejs_dir = pnpm_home.join("nodejs");
    std::fs::create_dir_all(&global_bin).unwrap();
    std::fs::create_dir_all(nodejs_dir.join("18.12.0")).unwrap();

    let cmd_shim = global_bin.join("node.cmd");
    let ps1_shim = global_bin.join("node.ps1");
    std::fs::write(&cmd_shim, r#"@"%~dp0\..\nodejs\18.12.0\node.exe" %*"#).unwrap();
    std::fs::write(&ps1_shim, r#"& "$PSScriptRoot\..\nodejs\18.12.0\node.exe" @args"#).unwrap();

    let output = pacquet
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("PATH", prepend_to_path(&global_bin))
        .with_args(["--global", "env", "rm", "18.12.0"])
        .output()
        .expect("run pacquet env rm");

    assert!(output.status.success(), "stderr={}", String::from_utf8_lossy(&output.stderr));
    assert!(!cmd_shim.exists());
    assert!(!ps1_shim.exists());
}

#[test]
fn remove_preserves_windows_cmd_shims_targeting_longer_version() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm_home");
    let global_bin = pnpm_home.join("bin");
    let nodejs_dir = pnpm_home.join("nodejs");
    std::fs::create_dir_all(&global_bin).unwrap();
    std::fs::create_dir_all(nodejs_dir.join("18.1.0")).unwrap();
    std::fs::create_dir_all(nodejs_dir.join("18.10.0")).unwrap();

    let cmd_shim = global_bin.join("node.cmd");
    std::fs::write(&cmd_shim, r#"@"%~dp0\..\nodejs\18.10.0\node.exe" %*"#).unwrap();

    let output = pacquet
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("PATH", prepend_to_path(&global_bin))
        .with_args(["--global", "env", "rm", "18.1.0"])
        .output()
        .expect("run pacquet env rm");

    assert!(output.status.success(), "stderr={}", String::from_utf8_lossy(&output.stderr));
    assert!(cmd_shim.exists());
    assert!(!nodejs_dir.join("18.1.0").exists());
    assert!(nodejs_dir.join("18.10.0").exists());
}

fn seed_custom_global_node(custom_pkg_dir: &std::path::Path, version: &str) -> std::path::PathBuf {
    let install_dir = custom_pkg_dir.join("install-node");
    let node_pkg_dir = install_dir.join("node_modules").join("node");
    std::fs::create_dir_all(&node_pkg_dir).unwrap();
    std::fs::write(
        install_dir.join("package.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "engines": {
                "runtime": { "name": "node", "version": version, "onFail": "download" },
            },
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        node_pkg_dir.join("package.json"),
        serde_json::to_string_pretty(&serde_json::json!({
            "name": "node",
            "version": version,
            "bin": { "node": "bin/node" }
        }))
        .unwrap(),
    )
    .unwrap();
    let link = custom_pkg_dir.join("hash-node");
    pnpm_fs::symlink_dir(&install_dir, &link).unwrap();
    link
}

#[test]
fn remove_with_custom_global_dir_removes_configured_global_node() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm_home");
    let global_bin = pnpm_home.join("bin");
    let custom_global_dir = root.path().join("custom_global");
    let custom_pkg_dir = custom_global_dir.join("v11");
    std::fs::create_dir_all(&global_bin).unwrap();
    let linked_pkg = seed_custom_global_node(&custom_pkg_dir, "18.12.0");

    let output = pacquet
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("PATH", prepend_to_path(&global_bin))
        .with_args([
            "--global",
            &format!("--global-dir={}", custom_global_dir.display()),
            "env",
            "rm",
            "18.12.0",
        ])
        .output()
        .expect("run pacquet env rm");

    assert!(output.status.success(), "stderr={}", String::from_utf8_lossy(&output.stderr));
    assert!(!linked_pkg.exists());
}

#[test]
fn remove_deletes_a_global_node_package_when_the_global_bin_is_not_on_path() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let pnpm_home = root.path().join("pnpm_home");
    let global_bin = pnpm_home.join("bin");
    let custom_global_dir = root.path().join("custom_global");
    std::fs::create_dir_all(&global_bin).unwrap();
    let linked_pkg = seed_custom_global_node(&custom_global_dir.join("v11"), "18.12.0");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        linked_pkg.join("node_modules/node/bin/node"),
        global_bin.join("node"),
    )
    .unwrap();

    let output = pacquet
        .with_env("PNPM_HOME", &pnpm_home)
        .with_args([
            "--global",
            &format!("--global-dir={}", custom_global_dir.display()),
            "env",
            "rm",
            "18.12.0",
        ])
        .output()
        .expect("run pacquet env rm");

    assert!(output.status.success(), "stderr={}", String::from_utf8_lossy(&output.stderr));
    assert!(!linked_pkg.exists());
    #[cfg(unix)]
    assert!(
        global_bin
            .join("node")
            .symlink_metadata()
            .is_err(),
    );
}

#[cfg(unix)]
#[test]
fn env_list_use_and_remove_support_leading_v_and_prerelease_channels() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let mut server = mockito::Server::new();
    let version = "22.0.0-rc.1";
    let _mocks = crate::install_runtimes::mock_node_release(&mut server, version);

    let pnpm_home = root.path().join("pnpm_home");
    let global_bin = pnpm_home.join("bin");
    std::fs::create_dir_all(&global_bin).unwrap();
    std::fs::write(
        pnpm_home.join("pnpm-workspace.yaml"),
        format!(
            "storeDir: {}\ncacheDir: {}\nnodeDownloadMirrors:\n  rc: '{}/'\n",
            root.path().join("store").display(),
            root.path().join("cache").display(),
            server.url(),
        ),
    )
    .unwrap();
    let _ = &npmrc_info;

    let config_home = root.path().join("xdg-config");
    let run = |args: &[&str]| {
        crate::_utils::pnpm_in(&workspace)
            .with_env("PNPM_HOME", &pnpm_home)
            .with_env("XDG_CONFIG_HOME", &config_home)
            .with_env("PATH", prepend_to_path(&global_bin))
            .with_args(args)
            .output()
            .expect("run pacquet env")
    };

    let list_out = run(&["env", "list", "--remote", "v22.0.0-rc.1"]);
    assert!(
        list_out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&list_out.stdout),
        String::from_utf8_lossy(&list_out.stderr),
    );
    assert!(
        String::from_utf8_lossy(&list_out.stdout).contains("22.0.0-rc.1"),
        "stdout={}",
        String::from_utf8_lossy(&list_out.stdout),
    );

    let use_out = run(&["env", "use", "-g", "v22.0.0-rc.1"]);
    assert!(
        use_out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&use_out.stdout),
        String::from_utf8_lossy(&use_out.stderr),
    );

    let remove_out = run(&["env", "remove", "-g", "v22.0.0-rc.1"]);
    assert!(
        remove_out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&remove_out.stdout),
        String::from_utf8_lossy(&remove_out.stderr),
    );
    assert!(
        pnpm_global::find_global_package(&pnpm_home.join("global/v11"), "node").unwrap().is_none(),
        "node global package should be removed",
    );

    let reinstall_out = run(&["env", "use", "-g", "v22.0.0-rc.1"]);
    assert!(reinstall_out.status.success());
    assert!(
        pnpm_global::find_global_package(&pnpm_home.join("global/v11"), "node").unwrap().is_some(),
        "node global package should be reinstalled",
    );
    let remove_rc = run(&["env", "remove", "-g", "rc/22.0.0-rc.1"]);
    assert!(remove_rc.status.success(), "stderr={}", String::from_utf8_lossy(&remove_rc.stderr));
    assert!(
        pnpm_global::find_global_package(&pnpm_home.join("global/v11"), "node").unwrap().is_none(),
        "node global package should be removed by rc/22.0.0-rc.1",
    );

    let legacy_dir = pnpm_home.join("nodejs/22.14.0");
    std::fs::create_dir_all(&legacy_dir).unwrap();
    let remove_stable_v = run(&["env", "remove", "-g", "v22.14.0"]);
    assert!(
        remove_stable_v.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&remove_stable_v.stderr),
    );
    assert!(!legacy_dir.exists());
}
