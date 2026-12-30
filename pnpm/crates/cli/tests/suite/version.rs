use crate::_utils::{
    append_workspace_yaml_key,
    read_v11_bundle_path,
    set_minimum_release_age,
    v11_in,
    write_fake_bin,
};
use command_extra::CommandExtra;
use pnpm_config::WorkspaceSettings;
use pnpm_lockfile::EnvLockfile;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    stall_report::{
        STALL_DEADLINE,
        output_within,
    },
};
use pretty_assertions::assert_eq;
use std::{
    collections::BTreeMap,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
    process::{
        Command,
        Stdio,
    },
};

#[test]
fn version_flag_prints_the_bare_version() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();

    let output = pacquet
        .with_arg("--version")
        .output()
        .expect("run pacquet --version");
    dbg!(&output);
    assert!(output.status.success(), "pacquet --version should succeed");
    assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{}\n", pnpm_config::PNPM_VERSION));

    drop(root);
}

/// A reader that closed stdout, as `pnpm --version | true` does, has all
/// the output it wants, so pnpm exits 0 instead of aborting
/// (pnpm/tasks#132).
#[test]
fn version_flag_exits_zero_when_stdout_is_closed() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let (stdout_reader, stdout_writer) = io::pipe().expect("create stdout pipe");
    drop(stdout_reader);

    let output = pacquet
        .with_arg("--version")
        .with_stdout(Stdio::from(stdout_writer))
        .output()
        .expect("run pacquet --version");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");

    drop(root);
}

/// A stdout that refuses the write for another reason than a closed pipe
/// leaves the output incomplete, so the command fails.
#[test]
#[cfg(target_os = "linux")]
fn version_flag_fails_when_stdout_is_full() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .expect("open /dev/full");

    let output = pacquet
        .with_arg("--version")
        .with_stdout(Stdio::from(full))
        .output()
        .expect("run pacquet --version");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed to write to stdout"), "{stderr}");

    drop(root);
}

#[test]
#[cfg(unix)]
fn version_flags_do_not_modify_the_project_directory() {
    use std::time::{
        Duration,
        UNIX_EPOCH,
    };

    for args in [vec!["--version"], vec!["-v"], vec!["--store-dir=", "--version"]] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        let modified = UNIX_EPOCH + Duration::from_hours(262_968);
        fs::File::open(&workspace)
            .expect("open workspace directory")
            .set_times(fs::FileTimes::new().set_modified(modified))
            .expect("set directory timestamp");

        let output = test_command(pacquet, root.path())
            .with_args(&args)
            .output()
            .expect("run version flag");
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("{}\n", pnpm_config::PNPM_VERSION),
        );
        // Creating and deleting a probe leaves no file but changes the directory timestamp.
        assert_eq!(
            fs::metadata(&workspace)
                .unwrap()
                .modified()
                .unwrap(),
            modified,
            "{args:?}",
        );
        assert!(!root.path().join("pnpm-home").exists());
    }
}

#[test]
#[cfg(windows)]
fn version_flags_do_not_modify_the_project_directory() {
    for args in [vec!["--version"], vec!["-v"], vec!["--store-dir=", "--version"]] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
        let output = test_command(pacquet, root.path())
            .with_args(&args)
            .output()
            .expect("run version flag");
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("{}\n", pnpm_config::PNPM_VERSION),
        );
        assert!(!root.path().join("pnpm-home").exists());
        assert_eq!(fs::read_dir(&workspace).unwrap().count(), 0);
    }
}

#[test]
fn version_flag_accepts_shamefully_hoist() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();

    let output = pacquet
        .with_args(["--shamefully-hoist=true", "--version"])
        .output()
        .expect("run pacquet --shamefully-hoist=true --version");
    dbg!(&output);
    assert!(output.status.success(), "pacquet should accept --shamefully-hoist");
    assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{}\n", pnpm_config::PNPM_VERSION));

    drop(root);
}

#[test]
fn version_flag_rejects_invalid_shamefully_hoist_value() {
    for flag in ["--shamefully-hoist=yes", "--config.shamefully-hoist=yes"] {
        let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
        let output = pacquet
            .with_args([flag, "--version"])
            .output()
            .expect("run pacquet with an invalid shamefully-hoist value");
        dbg!(&output);
        assert!(!output.status.success(), "pacquet should reject {flag}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("shamefully-hoist"));
        drop(root);
    }
}

#[test]
fn short_version_flag_prints_the_bare_version() {
    let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();

    let output = pacquet
        .with_arg("-v")
        .output()
        .expect("run pacquet -v");
    dbg!(&output);
    assert!(output.status.success(), "pacquet -v should succeed");
    assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{}\n", pnpm_config::PNPM_VERSION));

    drop(root);
}

#[test]
fn version_flag_switches_to_project_package_manager_version() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"packageManager":"pnpm@9.3.0"}"#)
        .expect("write package.json");

    let output = test_command(pacquet, root.path())
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["--version"])
        .output()
        .expect("run pacquet --version");
    dbg!(&output);
    assert!(output.status.success(), "pacquet --version should succeed");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    drop((root, mock_instance));
}

/// An option only the pinned pnpm knows reaches that pnpm, instead of being
/// rejected by this one before it switches (pnpm/pnpm#16353).
#[test]
fn unknown_option_goes_to_the_pinned_pnpm() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"packageManager":"pnpm@9.3.0"}"#)
        .expect("write package.json");

    for args in [
        &["install", "--only-the-pinned-pnpm-knows"][..],
        &["i", "--only-the-pinned-pnpm-knows"],
        &["--only-the-pinned-pnpm-knows", "install"],
        &["install", "--config.recursive-install=false", "--only-the-pinned-pnpm-knows"],
        &["--save-prefix", "~", "add", "example", "--only-the-pinned-pnpm-knows"],
        &["install", "--frozen-lockfile=false", "--only-the-pinned-pnpm-knows"],
    ] {
        let output = test_command(pnpm_in(&workspace), root.path())
            .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
            .with_args(args)
            .output()
            .expect("run pacquet with an unknown option");
        dbg!(&output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stderr.contains("unexpected argument"),
            "{args:?}: this pnpm rejected it: {stderr}",
        );
        assert!(
            stdout.contains("Unknown option: 'only-the-pinned-pnpm-knows'"),
            "{args:?}: the pinned pnpm should have parsed the command line; stdout:\n{stdout}",
        );
    }

    drop((root, mock_instance));
}

/// A command the parsed command line would not switch keeps this pnpm's
/// rejection: a config command outside `--location project`, reached
/// through its alias, and a global command, with `-g` in a short cluster.
#[test]
fn unknown_option_stays_rejected_for_commands_that_do_not_switch() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"packageManager":"pnpm@9.3.0"}"#)
        .expect("write package.json");

    for args in [
        &["c", "list", "--only-the-pinned-pnpm-knows"][..],
        &["add", "-gE", "is-positive", "--only-the-pinned-pnpm-knows"],
    ] {
        let output = test_command(pnpm_in(&workspace), root.path())
            .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
            .with_args(args)
            .output()
            .expect("run pacquet with an unknown option");
        dbg!(&output);
        assert!(!output.status.success(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("unexpected argument"),
            "{args:?}",
        );
    }

    drop((root, mock_instance));
}

#[test]
fn unknown_option_is_rejected_without_a_pin_to_switch_to() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{"name":"project"}"#).expect("write package.json");

    let output = test_command(pacquet, root.path())
        .with_args(["install", "--only-the-pinned-pnpm-knows"])
        .output()
        .expect("run pacquet install with an unknown option");
    dbg!(&output);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unexpected argument"));

    drop(root);
}

/// The engine is installed into the shared global virtual store and the
/// directory the install runs from is thrown away. A project that selects
/// the hoisted linker must not drag the engine into that directory
/// (pnpm/pnpm#14595).
#[test]
fn version_flag_switches_to_the_pinned_version_under_the_hoisted_node_linker() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(workspace.join("package.json"), r#"{"packageManager":"pnpm@9.3.0"}"#)
        .expect("write package.json");
    fs::write(workspace.join("pnpm-workspace.yaml"), "nodeLinker: hoisted\n")
        .expect("write pnpm-workspace.yaml");

    let output = test_command(pacquet, root.path())
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["--version"])
        .output()
        .expect("run pacquet --version");
    dbg!(&output);
    assert!(output.status.success(), "pacquet --version should succeed");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    drop((root, mock_instance));
}

/// The project's `nodeVersion` describes the Node.js its dependencies run on,
/// not the one running the pinned pnpm. The engine must land in the slot the
/// next command looks up, so a second command reuses it without the registry.
#[test]
fn version_flag_reuses_the_pinned_engine_when_node_version_names_another_major() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        r#"{"devEngines":{"packageManager":{"name":"pnpm","version":"9.3.0","onFail":"download"}}}"#,
    )
    .expect("write package.json");
    let other_node_version = match pnpm_graph_hasher::detect_node_major() {
        Some(20) => "22.0.0",
        _ => "20.0.0",
    };
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        format!("nodeVersion: {other_node_version}\n"),
    )
    .expect("write pnpm-workspace.yaml");

    let output = test_command(pnpm_in(&workspace), root.path())
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["--version"])
        .output()
        .expect("run pacquet --version");
    dbg!(&output);
    assert!(output.status.success(), "the first pacquet --version should install the engine");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    let output = test_command(pnpm_in(&workspace), root.path())
        .with_env("PNPM_CONFIG_REGISTRY", "http://127.0.0.1:9/")
        .with_env("PNPM_CONFIG_FETCH_RETRIES", "0")
        .with_args(["--version"])
        .output()
        .expect("run pacquet --version against an unreachable registry");
    dbg!(&output);
    assert!(
        output.status.success(),
        "the second pacquet --version should reuse the installed engine",
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    drop((root, mock_instance));
}

#[test]
fn version_flag_installs_the_pinned_engine_for_the_host_when_supported_architectures_exclude_it() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        r#"{"devEngines":{"packageManager":{"name":"pnpm","version":"9.3.0","onFail":"download"}}}"#,
    )
    .expect("write package.json");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "supportedArchitectures:\n  os: [this-os-does-not-exist]\n",
    )
    .expect("write pnpm-workspace.yaml");

    let output = test_command(pnpm_in(&workspace), root.path())
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["--version"])
        .output()
        .expect("run pacquet --version");
    dbg!(&output);
    assert!(output.status.success(), "the first pacquet --version should install the engine");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    let output = test_command(pnpm_in(&workspace), root.path())
        .with_env("PNPM_CONFIG_REGISTRY", "http://127.0.0.1:9/")
        .with_env("PNPM_CONFIG_FETCH_RETRIES", "0")
        .with_args(["--version"])
        .output()
        .expect("run pacquet --version against an unreachable registry");
    dbg!(&output);
    assert!(
        output.status.success(),
        "the second pacquet --version should reuse the installed engine",
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    drop((root, mock_instance));
}

fn assert_pinned_engine_installs_and_reuses_with_workspace_yaml(workspace_yaml: &str) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_dev_engine_pin(&workspace, "9.3.0");
    fs::write(workspace.join("pnpm-workspace.yaml"), workspace_yaml)
        .expect("write pnpm-workspace.yaml");

    let output = test_command(pnpm_in(&workspace), root.path())
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["--version"])
        .output()
        .expect("run pacquet --version");
    dbg!(&output);
    assert!(
        output.status.success(),
        "the first pacquet --version should install the engine for:\n{workspace_yaml}",
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    let output = test_command(pnpm_in(&workspace), root.path())
        .with_env("PNPM_CONFIG_REGISTRY", "http://127.0.0.1:9/")
        .with_env("PNPM_CONFIG_FETCH_RETRIES", "0")
        .with_args(["--version"])
        .output()
        .expect("run pacquet --version against an unreachable registry");
    dbg!(&output);
    assert!(
        output.status.success(),
        "the second pacquet --version should reuse the installed engine for:\n{workspace_yaml}",
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    drop((root, mock_instance));
}

#[test]
fn version_flag_reuses_the_pinned_engine_when_side_effects_cache_excludes_all() {
    assert_pinned_engine_installs_and_reuses_with_workspace_yaml(
        "sideEffectsCache:\n  exclude:\n    - '*'\n",
    );
}

#[test]
fn version_flag_reuses_the_pinned_engine_when_optional_deps_are_disabled() {
    assert_pinned_engine_installs_and_reuses_with_workspace_yaml("optional: false\n");
}

#[test]
fn version_flag_reuses_the_pinned_engine_when_project_disables_modules_dir_symlinks() {
    assert_pinned_engine_installs_and_reuses_with_workspace_yaml(
        "virtualStoreOnly: true\nenableModulesDir: false\nsymlink: false\n",
    );
}

#[test]
#[cfg(unix)]
fn version_flag_reuses_the_pinned_engine_when_engine_strict_is_enabled() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let registry = start_registry_with_synthetic_pnpm_and_engines(
        root.path(),
        "99.0.0",
        synthetic_99_script().as_bytes(),
        Some(serde_json::json!({ "node": "<0.0.1" })),
    );
    write_dev_engine_pin(&workspace, "99.0.0");
    fs::write(workspace.join("pnpm-workspace.yaml"), "engineStrict: true\n")
        .expect("write pnpm-workspace.yaml");

    let output = version_command(root.path(), &workspace, registry.url())
        .with_env("PNPM_CONFIG_HTTPS_PROXY", "http://127.0.0.1:9/")
        .with_env("HTTPS_PROXY", "http://127.0.0.1:9/")
        .with_env("PNPM_CONFIG_NO_PROXY", "127.0.0.1,localhost")
        .with_env("NO_PROXY", "127.0.0.1,localhost")
        .with_env("PNPM_CONFIG_FETCH_RETRIES", "0")
        .output()
        .expect("run pacquet --version");
    dbg!(&output);
    assert!(
        output.status.success(),
        "the first pacquet --version should install the engine despite engineStrict",
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "99.0.0\n");

    let output = test_command(pnpm_in(&workspace), root.path())
        .with_env("PNPM_CONFIG_REGISTRY", "http://127.0.0.1:9/")
        .with_env("PNPM_CONFIG_FETCH_RETRIES", "0")
        .with_args(["--version"])
        .output()
        .expect("run pacquet --version against an unreachable registry");
    dbg!(&output);
    assert!(
        output.status.success(),
        "the second pacquet --version should reuse the installed engine despite engineStrict",
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "99.0.0\n");

    drop((root, registry));
}

/// An install that applied the project's `supportedArchitectures` left the
/// shared `@pnpm/exe` slot without the host's platform package and bins.
#[test]
fn version_flag_reinstalls_a_pinned_engine_slot_missing_the_host_binary() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        r#"{"devEngines":{"packageManager":{"name":"pnpm","version":"9.3.0","onFail":"download"}}}"#,
    )
    .expect("write package.json");
    let run = || {
        test_command(pnpm_in(&workspace), root.path())
            .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
            .with_args(["--version"])
            .output()
            .expect("run pacquet --version")
    };

    let output = run();
    dbg!(&output);
    assert!(output.status.success(), "the first pacquet --version should install the engine");
    remove_host_platform_package(&root.path().join("pnpm-home"));

    let output = run();
    dbg!(&output);
    assert!(output.status.success(), "the second pacquet --version should repair the engine");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    drop((root, mock_instance));
}

fn remove_host_platform_package(pnpm_home: &Path) {
    let links = fs::read_dir(pnpm_home.join("package-manager-store"))
        .expect("read the engine store")
        .map(|entry| {
            entry
                .expect("read an engine store entry")
                .path()
                .join("links")
        })
        .find(|links| links.is_dir())
        .expect("find the engine store's links directory");
    let is_platform_package = |entry: &fs::DirEntry| entry.file_name() != "exe";
    for slot in fs::read_dir(links.join("@pnpm/exe/9.3.0")).expect("read the @pnpm/exe slots") {
        let slot = slot.expect("read an @pnpm/exe slot").path();
        fs::remove_dir_all(slot.join("bin")).expect("remove the linked bins");
        let deps =
            fs::read_dir(slot.join("node_modules/@pnpm")).expect("read the slot's @pnpm deps");
        for dep in deps
            .map(|dep| dep.expect("read a slot dependency"))
            .filter(is_platform_package)
        {
            fs::remove_file(dep.path())
                .or_else(|_| fs::remove_dir(dep.path()))
                .expect("remove the platform package link");
        }
    }
    let scope = fs::read_dir(links.join("@pnpm")).expect("read the @pnpm slots");
    for package in scope
        .map(|package| package.expect("read an @pnpm slot"))
        .filter(is_platform_package)
    {
        fs::remove_dir_all(package.path()).expect("remove the platform package slot");
    }
}

#[test]
fn child_pnpm_selects_the_version_for_its_own_directory() {
    let CommandTempCwd { pacquet, root, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let project_a = root.path().join("a");
    let project_b = root.path().join("b");
    fs::create_dir_all(&project_a).expect("create project a");
    fs::create_dir_all(&project_b).expect("create project b");
    fs::write(project_a.join("package.json"), r#"{"packageManager":"pnpm@9.3.0"}"#)
        .expect("write project a package.json");
    fs::write(project_b.join("package.json"), r#"{"packageManager":"pnpm@9.1.3"}"#)
        .expect("write project b package.json");

    let version_script = root.path().join("child-version.cjs");
    fs::write(
        &version_script,
        r"
        const { spawnSync } = require('node:child_process')
        const result = spawnSync('pnpm', ['--version'], {
          cwd: process.argv[2],
          encoding: 'utf8',
        })
        if (result.status !== 0) throw new Error(result.stderr)
        process.stdout.write(result.stdout)
    ",
    )
    .expect("write child version script");
    let mut command = test_command(pacquet, root.path())
        .with_current_dir(&project_a)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["exec", "node"])
        .with_arg(&version_script)
        .with_arg(&project_b);
    let output = output_within(&mut command, STALL_DEADLINE);
    dbg!(&output);
    assert!(output.status.success(), "child pnpm should succeed");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.1.3\n");

    drop((root, mock_instance));
}

/// `--version` runs the pre-command checks, that is what lets it switch to
/// the pinned pnpm above. A pin the running pnpm already satisfies has nothing
/// to switch to, but it is still recorded, so the entry does not depend on
/// which command the project saw first.
#[test]
fn version_flag_records_a_pinned_package_manager_it_does_not_need_to_switch_to() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry_with_pnpm_version(pnpm_config::PNPM_VERSION);
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let pinned = pnpm_config::PNPM_VERSION;
    fs::write(
        workspace.join("package.json"),
        format!(r#"{{"devEngines":{{"packageManager":{{"name":"pnpm","version":"{pinned}"}}}}}}"#),
    )
    .expect("write package.json");

    let output = test_command(pacquet, root.path())
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_args(["--version"])
        .output()
        .expect("run pacquet --version");
    dbg!(&output);
    assert!(output.status.success(), "pacquet --version should succeed");
    assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{pinned}\n"));

    let env_lockfile = EnvLockfile::read(&workspace)
        .expect("read the written env lockfile")
        .expect("the env lockfile should have been written");
    let recorded = env_lockfile.importers[EnvLockfile::ROOT_IMPORTER_KEY]
        .package_manager_dependencies
        .as_ref()
        .expect("packageManagerDependencies should be recorded");
    assert_eq!(recorded["pnpm"].specifier, pinned);
    assert_eq!(recorded["pnpm"].version, pinned);

    drop((root, mock_instance));
}

/// A range pin is resolved once, and the lockfile then names the one pnpm
/// every contributor on the project runs. A running pnpm that satisfies the
/// range as well is not automatically that one.
#[test]
fn version_flag_switches_to_the_version_a_range_pin_resolved_to() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_dev_engine_pin(&workspace, "9.3.0");

    let output = version_output(root.path(), &workspace, mock_instance.url());
    dbg!(&output);
    assert!(output.status.success(), "pacquet --version should succeed");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    write_dev_engine_pin(&workspace, ">=0.0.0");

    let output = version_output(root.path(), &workspace, mock_instance.url());
    dbg!(&output);
    assert!(output.status.success(), "pacquet --version should succeed");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    drop((root, mock_instance));
}

#[test]
fn version_flag_records_the_minimum_release_age_exclude_of_the_pnpm_it_switches_to() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_dev_engine_pin(&workspace, "9.3.0");
    set_minimum_release_age(&workspace, 60 * 24 * 365 * 100);
    // Loose mode records the exclude without the prompt, which needs a terminal.
    append_workspace_yaml_key(&workspace, "minimumReleaseAgeStrict", false);

    let output = version_output(root.path(), &workspace, mock_instance.url());
    dbg!(&output);
    assert!(output.status.success(), "pacquet --version should succeed");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");

    assert_records_the_pnpm_exe_exclude(&workspace);

    drop((root, mock_instance));
}

#[test]
fn version_flag_records_the_minimum_release_age_exclude_in_a_project_without_a_workspace_manifest()
{
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_dev_engine_pin(&workspace, "9.3.0");
    fs::remove_file(workspace.join("pnpm-workspace.yaml")).expect("remove pnpm-workspace.yaml");

    let output = version_command(root.path(), &workspace, mock_instance.url())
        .with_env("PNPM_CONFIG_MINIMUM_RELEASE_AGE", (60 * 24 * 365 * 100).to_string())
        .with_env("PNPM_CONFIG_MINIMUM_RELEASE_AGE_STRICT", "false")
        .output()
        .expect("run pacquet --version");
    dbg!(&output);
    assert!(output.status.success(), "pacquet --version should succeed");
    assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");
    assert_records_the_pnpm_exe_exclude(&workspace);

    drop((root, mock_instance));
}

#[test]
fn a_global_command_does_not_record_the_minimum_release_age_exclude_in_the_project() {
    use assert_cmd::cargo::CommandCargoExt as _;
    use pnpm_testing_utils_registry::command_env::CommandTestExt as _;
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    write_dev_engine_pin(&workspace, "9.3.0");
    set_minimum_release_age(&workspace, 60 * 24 * 365 * 100);
    append_workspace_yaml_key(&workspace, "minimumReleaseAgeStrict", false);
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");

    let command = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(&workspace)
        .without_ambient_pnpm_config();
    let pnpm_home = root.path().join("pnpm-home");
    let global_bin = pnpm_home.join("bin");
    let path = std::env::join_paths(
        std::iter::once(global_bin)
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
    )
    .expect("join PATH");
    let output = test_command(command, root.path())
        .with_env("PNPM_HOME", &pnpm_home)
        .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
        .with_env("PATH", path)
        .with_args(["root", "-g"])
        .output()
        .expect("run pacquet root -g");
    assert!(output.status.success(), "pacquet root -g should succeed");
    let global_dir = String::from_utf8_lossy(&output.stdout);
    let expected = format!("global/{}", pnpm_config::GLOBAL_LAYOUT_VERSION);
    assert!(Path::new(global_dir.trim_end()).ends_with(&expected), "{global_dir}");
    assert_eq!(fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml"), yaml);

    drop((root, mock_instance));
}

fn assert_records_the_pnpm_exe_exclude(workspace: &Path) {
    let settings = WorkspaceSettings::load_at(workspace)
        .expect("read pnpm-workspace.yaml")
        .expect("pnpm-workspace.yaml exists");
    // pnpm 9 installs as `@pnpm/exe` plus its platform packages, whose names
    // differ per host, so `@pnpm/exe` is the entry every platform records.
    let excludes = settings.minimum_release_age_exclude.unwrap_or_default();
    assert!(
        excludes
            .iter()
            .any(|entry| entry == "@pnpm/exe@9.3.0"),
        "{excludes:?}",
    );
}

#[test]
#[cfg(unix)]
fn version_flag_reports_a_pin_it_cannot_record() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry_with_pnpm_version(pnpm_config::PNPM_VERSION);
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let pinned = pnpm_config::PNPM_VERSION;
    fs::write(
        workspace.join("package.json"),
        format!(r#"{{"devEngines":{{"packageManager":{{"name":"pnpm","version":"{pinned}"}}}}}}"#),
    )
    .expect("write package.json");

    let writable = fs::metadata(&workspace).expect("read the workspace permissions").permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&workspace, read_only).expect("make the workspace read-only");
    let output = workspace_rejects_writes(&workspace)
        .then(|| {
            test_command(pacquet, root.path())
                .with_env("PNPM_CONFIG_REGISTRY", mock_instance.url())
                .with_args(["--version"])
                .output()
                .expect("run pacquet --version")
        });
    fs::set_permissions(&workspace, writable).expect("make the workspace writable again");

    let output =
        output.expect("the read-only bit must reject writes; do not run this test as root");
    dbg!(&output);
    assert!(output.status.success(), "pacquet --version should survive a read-only project");
    assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{pinned}\n"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Cannot use the pnpm version this project pins"), "{stderr}");
    assert!(
        EnvLockfile::read(&workspace).expect("read the env lockfile").is_none(),
        "a read-only project cannot have recorded the pin",
    );

    drop((root, mock_instance));
}

/// Whether the read-only bit set above actually stops a write. It does not
/// when the test runs as root, and the case above then has nothing to
/// observe, so it fails rather than passing without having run.
#[cfg(unix)]
fn workspace_rejects_writes(workspace: &Path) -> bool {
    let probe = workspace.join("write-probe");
    if fs::write(&probe, "").is_err() {
        return true;
    }
    fs::remove_file(&probe).expect("remove the write probe");
    false
}

#[test]
fn version_flag_succeeds_when_the_project_pins_another_package_manager() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{"packageManager":"yarn@4.0.0"}"#)
        .expect("write package.json");

    let output = test_command(pacquet, root.path())
        .with_arg("--version")
        .output()
        .expect("run pacquet --version");

    assert!(output.status.success(), "running --version must succeed: {output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), pnpm_config::PNPM_VERSION);

    drop(root);
}

#[test]
fn help_flag_succeeds_when_the_project_pins_another_package_manager() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{"packageManager":"yarn@4.0.0"}"#)
        .expect("write package.json");

    let output = test_command(pacquet, root.path())
        .with_arg("--help")
        .output()
        .expect("run pacquet --help");

    assert!(output.status.success(), "running --help must succeed: {output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("Usage:"));

    drop(root);
}

/// The pinned pnpm's bin is a shell script that forks several processes
/// before it reaches the native binary, so the switch, and `pnpm with`, run
/// the binary directly. On musl, pnpm 9.3.0 installs as JavaScript `pnpm`,
/// which has no native binary to run.
#[test]
#[cfg_attr(not(unix), ignore = "the spy requires a POSIX shell shim")]
#[cfg_attr(target_env = "musl", ignore = "pnpm 9.3.0 installs as JavaScript on musl")]
fn switching_runs_the_native_binary_of_the_pinned_pnpm_without_its_shell_shim() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let registry = mock_instance.url();
    write_dev_engine_pin(&workspace, "9.3.0");
    let with_version = || {
        test_command(pnpm_in(&workspace), root.path())
            .with_env("PNPM_CONFIG_REGISTRY", registry)
            .with_args(["with", "9.3.0", "--version"])
            .output()
            .expect("run pacquet with 9.3.0 --version")
    };
    let switch_version = || version_output(root.path(), &workspace, registry);
    // The first runs record the pin and relink the engine's bins, which would
    // overwrite the spy below.
    for output in [switch_version(), switch_version(), with_version(), with_version()] {
        dbg!(&output);
        assert!(output.status.success());
    }

    let shim = engine_shim(&root.path().join("pnpm-home/package-manager-store/v11/links"));
    let shim_ran = root.path().join("shim-ran");
    let script = fs::read_to_string(&shim).expect("read the engine's pnpm shim");
    let (shebang, body) = script.split_once('\n').expect("the shim has a shebang");
    fs::write(&shim, format!("{shebang}\necho ran >> '{}'\n{body}", shim_ran.display()))
        .expect("add a spy to the engine's pnpm shim");

    let assert_skips_the_shim = |command: &str, output: std::process::Output| {
        dbg!(&output);
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "9.3.0\n");
        assert!(!shim_ran.exists(), "{command} ran the pinned pnpm through its shell shim");
    };
    assert_skips_the_shim("the switch", switch_version());
    assert_skips_the_shim("pnpm with", with_version());
    let script = fs::read_to_string(&shim).expect("read the engine's pnpm shim");
    assert!(script.contains("echo ran"), "the spy was overwritten, so it proves nothing");

    drop((root, mock_instance));
}

/// The `pnpm` bin of the one engine installed under `links`, at
/// `<scope>/<name>/<version>/<hash>/bin/pnpm`.
fn engine_shim(links: &Path) -> PathBuf {
    let shims: Vec<_> = walkdir::WalkDir::new(links)
        .into_iter()
        .flatten()
        .filter(|entry| entry.depth() == 5)
        .filter(|entry| entry.file_name() == "bin")
        .map(|entry| entry.path().join("pnpm"))
        .collect();
    assert_eq!(
        shims.len(),
        1,
        "expected one engine at {}/<scope>/<name>/<version>/<hash>/bin: {shims:?}",
        links.display(),
    );
    shims
        .into_iter()
        .next()
        .expect("one engine is installed")
}

#[cfg(unix)]
struct SwitchCase<'a> {
    manifest: &'a str,
    workspace_yaml: Option<&'a str>,
    registry_from_user_npmrc: bool,
    env_extra: Option<(&'a str, &'a str)>,
    cli_args: &'a [&'a str],
    expected_stdout: &'a str,
}

#[cfg(unix)]
fn switch_cases() -> [SwitchCase<'static>; 7] {
    [
        SwitchCase {
            manifest: r#"{"packageManager":"pnpm@99.0.0"}"#,
            workspace_yaml: None,
            registry_from_user_npmrc: false,
            env_extra: None,
            cli_args: &["--version"],
            expected_stdout: "99.0.0\n",
        },
        SwitchCase {
            manifest: r#"{"devEngines":{"packageManager":{"name":"pnpm","version":"99.0.0","onFail":"download"}}}"#,
            workspace_yaml: None,
            registry_from_user_npmrc: false,
            env_extra: None,
            cli_args: &["--version"],
            expected_stdout: "99.0.0\n",
        },
        SwitchCase {
            manifest: r#"{"devEngines":{"packageManager":{"name":"pnpm","version":"99.0.0","onFail":"error"}}}"#,
            workspace_yaml: Some("pmOnFail: download\n"),
            registry_from_user_npmrc: false,
            env_extra: None,
            cli_args: &["--version"],
            expected_stdout: "99.0.0\n",
        },
        SwitchCase {
            manifest: r#"{"packageManager":"pnpm@99.0.0"}"#,
            workspace_yaml: None,
            registry_from_user_npmrc: true,
            env_extra: None,
            cli_args: &["--version"],
            expected_stdout: "99.0.0\n",
        },
        SwitchCase {
            manifest: r#"{"devEngines":{"packageManager":{"name":"pnpm","version":"99.0.0","onFail":"error"}}}"#,
            workspace_yaml: Some("pmOnFail: error\n"),
            registry_from_user_npmrc: false,
            env_extra: Some(("pnpm_config_pm_on_fail", "download")),
            cli_args: &["--version"],
            expected_stdout: "99.0.0\n",
        },
        SwitchCase {
            manifest: r#"{"devEngines":{"packageManager":{"name":"pnpm","version":"99.0.0","onFail":"error"}}}"#,
            workspace_yaml: Some("pmOnFail: error\n"),
            registry_from_user_npmrc: false,
            env_extra: Some(("pnpm_config_pm_on_fail", "error")),
            cli_args: &["--pm-on-fail=download", "--version"],
            expected_stdout: "99.0.0\n",
        },
        SwitchCase {
            manifest: r#"{"packageManager":"pnpm@99.0.0"}"#,
            workspace_yaml: None,
            registry_from_user_npmrc: false,
            env_extra: None,
            cli_args: &["install", "--only-the-future-pnpm-knows"],
            expected_stdout: "99.0.0:install --only-the-future-pnpm-knows\n",
        },
    ]
}

#[cfg(unix)]
fn assert_version_switch_case(
    root: &Path,
    registry_url: &str,
    case_idx: usize,
    cli_label: &str,
    v11_bundle: Option<&std::ffi::OsStr>,
    case: &SwitchCase<'_>,
) {
    let case_dir = root.join(format!("case-{case_idx}-{cli_label}"));
    let workspace = case_dir.join("workspace");
    fs::create_dir_all(&workspace).expect("create case workspace");
    fs::write(workspace.join("package.json"), case.manifest).expect("write package.json");
    let mut ws_yaml =
        String::from("storeDir: ../store\ncacheDir: ../cache\nvirtualStoreType: project\n");
    if let Some(extra) = case.workspace_yaml {
        ws_yaml.push_str(extra);
    }
    fs::write(workspace.join("pnpm-workspace.yaml"), ws_yaml).expect("write pnpm-workspace.yaml");
    if case.registry_from_user_npmrc {
        fs::write(case_dir.join(".npmrc"), format!("registry={registry_url}\n"))
            .expect("write user .npmrc");
    }

    let base_cmd = match v11_bundle {
        Some(bundle) => v11_in(bundle, &workspace),
        None => pnpm_in(&workspace),
    };
    let mut cmd = test_command(base_cmd, &case_dir);
    if case.registry_from_user_npmrc {
        cmd = cmd.with_env("PNPM_CONFIG_NPMRC_AUTH_FILE", case_dir.join(".npmrc"));
    } else {
        cmd = cmd.with_env("PNPM_CONFIG_REGISTRY", registry_url);
    }
    cmd = cmd
        .with_env("PNPM_CONFIG_HTTPS_PROXY", "http://127.0.0.1:9/")
        .with_env("HTTPS_PROXY", "http://127.0.0.1:9/")
        .with_env("PNPM_CONFIG_NO_PROXY", "127.0.0.1,localhost")
        .with_env("NO_PROXY", "127.0.0.1,localhost")
        .with_env("PNPM_CONFIG_FETCH_RETRIES", "0")
        .with_args(case.cli_args);
    if let Some((k, v)) = case.env_extra {
        cmd = cmd.with_env(k, v);
    }
    let output = cmd.output().expect("run pnpm version switch");
    let cli_args = case.cli_args;
    assert!(
        output.status.success(),
        "case {case_idx} ({cli_label}, {cli_args:?}) failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        case.expected_stdout,
        "case {case_idx} ({cli_label}, {cli_args:?}) stderr:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
}

#[cfg(unix)]
fn synthetic_99_script() -> &'static str {
    concat!(
        "#!/bin/sh\n",
        "case \" $* \" in\n",
        "  *\" --version \"*|*\" -v \"*) echo \"99.0.0\" ;;\n",
        "  *) echo \"99.0.0:$*\" ;;\n",
        "esac\n",
    )
}

/// Switching upward to a newer pnpm release (`99.0.0`) works across every
/// setting source (`packageManager`, `devEngines.packageManager`,
/// `pnpm-workspace.yaml`, `.npmrc`, env var, CLI flag) and forwards flags
/// that only the newer release knows (pnpm/tasks#141, pnpm/tasks#144).
#[test]
#[cfg(unix)]
fn switches_up_to_a_newer_pnpm_across_setting_sources_and_unknown_options() {
    let CommandTempCwd { root, .. } = CommandTempCwd::init();
    let registry =
        start_registry_with_synthetic_pnpm(root.path(), "99.0.0", synthetic_99_script().as_bytes());

    for (case_idx, case) in switch_cases().iter().enumerate() {
        assert_version_switch_case(root.path(), registry.url(), case_idx, "v12", None, case);
    }

    drop((root, registry));
}

/// The TypeScript v11 CLI switches upward to a newer pnpm release (`99.0.0`)
/// across every setting source (`packageManager`, `devEngines.packageManager`,
/// `pnpm-workspace.yaml`, `.npmrc`, env var, CLI flag) and forwards flags
/// that only the newer release knows (pnpm/tasks#141, pnpm/tasks#144).
#[test]
#[cfg(unix)]
#[ignore = "requires PNPM_V11_BUNDLE; run with --run-ignored all in the convergence job"]
fn v11_switches_up_to_a_newer_pnpm_across_setting_sources_and_unknown_options() {
    let v11_bundle = read_v11_bundle_path().expect("PNPM_V11_BUNDLE must be set");
    let CommandTempCwd { root, .. } = CommandTempCwd::init();
    let registry =
        start_registry_with_synthetic_pnpm(root.path(), "99.0.0", synthetic_99_script().as_bytes());

    for (case_idx, case) in switch_cases().iter().enumerate() {
        assert_version_switch_case(
            root.path(),
            registry.url(),
            case_idx,
            "v11",
            Some(&v11_bundle),
            case,
        );
    }

    drop((root, registry));
}

/// The TypeScript v11 CLI (and any additional outer CLI binaries listed in
/// `PNPM_TEST_OUTER_CLIS`) switches up to the compiled v12 `pnpm` binary
/// (`HEAD`) served from local `pnpr`, and the delegated v12 binary executes
/// without re-switching.
#[test]
#[ignore = "requires PNPM_V11_BUNDLE; run with --run-ignored all in the convergence job"]
fn v11_switches_up_to_head_binary_from_local_registry() {
    use assert_cmd::cargo::CommandCargoExt as _;
    use pnpm_testing_utils_registry::command_env::CommandTestExt as _;
    let v11_bundle = read_v11_bundle_path().expect("PNPM_V11_BUNDLE must be set");
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let head_bin_path = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .get_program()
        .to_os_string();
    #[cfg(unix)]
    let head_bytes = {
        // Wrap the debug binary in a tiny exec trampoline so the fixture tarball
        // does not pack ~600 MB of unstripped DWARF debug info (which exceeds
        // Node.js's `ERR_STRING_TOO_LONG` limit during unpacking).
        format!("#!/bin/sh\nexec '{}' \"$@\"\n", Path::new(&head_bin_path).display()).into_bytes()
    };
    #[cfg(windows)]
    let head_bytes = fs::read(&head_bin_path).expect("read compiled pnpm binary");
    let head_version = pnpm_config::PNPM_VERSION;
    let registry = start_registry_with_synthetic_pnpm(root.path(), head_version, &head_bytes);

    fs::write(
        workspace.join("package.json"),
        format!(r#"{{"name":"app","version":"1.0.0","packageManager":"pnpm@{head_version}"}}"#),
    )
    .expect("write package.json");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "storeDir: ../store\ncacheDir: ../cache\nvirtualStoreType: project\n",
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(
        workspace.join(".npmrc"),
        format!("registry={}\nstore-dir=../store\ncache-dir=../cache\n", registry.url()),
    )
    .expect("write .npmrc");

    let mut outer_runners: Vec<(String, Command)> =
        vec![("v11-bundle".to_string(), v11_in(&v11_bundle, &workspace))];
    if let Ok(extra_clis) = std::env::var("PNPM_TEST_OUTER_CLIS") {
        for raw_entry in extra_clis.split(';') {
            let entry = raw_entry.trim();
            if entry.is_empty() {
                continue;
            }
            let cmd =
                Command::new(entry).with_current_dir(&workspace).without_ambient_pnpm_config();
            outer_runners.push((entry.to_string(), cmd));
        }
    }

    for (idx, (label, base_cmd)) in outer_runners.into_iter().enumerate() {
        let runner_root = root
            .path()
            .join(format!("outer-runner-{idx}"));
        fs::create_dir_all(&runner_root).expect("create outer runner root");
        let output = test_command(base_cmd, &runner_root)
            .with_env("PNPM_CONFIG_REGISTRY", registry.url())
            .with_env("PNPM_CONFIG_HTTPS_PROXY", "http://127.0.0.1:9/")
            .with_env("HTTPS_PROXY", "http://127.0.0.1:9/")
            .with_env("PNPM_CONFIG_NO_PROXY", "127.0.0.1,localhost")
            .with_env("NO_PROXY", "127.0.0.1,localhost")
            .with_env("PNPM_CONFIG_FETCH_RETRIES", "0")
            .with_arg("--version")
            .output()
            .expect("run outer CLI --version switching to HEAD");
        assert!(
            output.status.success(),
            "{label} -> HEAD --version failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
            format!("{head_version}\n"),
            "{label} stderr:\n{}",
            String::from_utf8_lossy(&output.stderr),
        );
    }

    drop((root, registry));
}

fn start_registry_with_synthetic_pnpm(
    root: &Path,
    version: &str,
    binary_bytes: &[u8],
) -> pnpm_testing_utils_registry::registry::TestRegistry {
    start_registry_with_synthetic_pnpm_and_engines(root, version, binary_bytes, None)
}

fn start_registry_with_synthetic_pnpm_and_engines(
    root: &Path,
    version: &str,
    binary_bytes: &[u8],
    engines: Option<serde_json::Value>,
) -> pnpm_testing_utils_registry::registry::TestRegistry {
    let platform = pnpm_graph_hasher::host_platform();
    let arch = pnpm_graph_hasher::host_arch();
    let libc = pnpm_graph_hasher::host_libc();
    let normalized_arch = if platform == "win32" && arch == "ia32" { "x86" } else { arch };
    let libc_suffix = if platform == "linux" && libc == "musl" { "-musl" } else { "" };
    let target = format!("{platform}-{normalized_arch}{libc_suffix}");
    let platform_pkg = format!("@pnpm/exe.{target}");
    let exe_name = if platform == "win32" { "pnpm.exe" } else { "pnpm" };

    let packages_dir = root.join(format!("synthetic-packages-{version}"));
    let pnpm_dir = packages_dir.join("pnpm").join(version);
    let exe_dir = packages_dir
        .join("@pnpm")
        .join(format!("exe.{target}"))
        .join(version);
    fs::create_dir_all(&pnpm_dir).expect("create synthetic pnpm package dir");
    fs::create_dir_all(&exe_dir).expect("create synthetic @pnpm/exe.<target> package dir");

    let mut pnpm_manifest = serde_json::json!({
        "name": "pnpm",
        "version": version,
        "bin": {
            "pnpm": "pnpm",
            "pn": "pn",
            "pnpx": "pnpx",
            "pnx": "pnx",
        },
        "optionalDependencies": {
            platform_pkg: version,
        },
    });
    if let Some(engines) = engines {
        pnpm_manifest["engines"] = engines;
    }
    fs::write(pnpm_dir.join("package.json"), pnpm_manifest.to_string())
        .expect("write synthetic pnpm package.json");
    for bin_name in ["pnpm", "pn", "pnpx", "pnx"] {
        fs::write(pnpm_dir.join(bin_name), "#!/bin/sh\necho placeholder\nexit 1\n")
            .expect("write placeholder bin");
    }

    fs::write(
        exe_dir.join("package.json"),
        serde_json::json!({
            "name": format!("@pnpm/exe.{target}"),
            "version": version,
            "os": [platform],
            "cpu": [arch],
        })
        .to_string(),
    )
    .expect("write synthetic @pnpm/exe.<target> package.json");
    let exe_path = exe_dir.join(exe_name);
    fs::write(&exe_path, binary_bytes).expect("write synthetic platform binary");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&exe_path, fs::Permissions::from_mode(0o755))
            .expect("set executable bit on synthetic platform binary");
    }

    let storage_dir = root.join(format!("synthetic-storage-{version}"));
    pnpr_fixtures::build_storage_at(&packages_dir, &storage_dir);
    pnpm_testing_utils_registry::registry::TestRegistry::start_static_with_storage(&storage_dir)
}

fn write_dev_engine_pin(workspace: &Path, version: &str) {
    fs::write(
        workspace.join("package.json"),
        format!(
            r#"{{"devEngines":{{"packageManager":{{"name":"pnpm","version":"{version}","onFail":"download"}}}}}}"#,
        ),
    )
    .expect("write package.json");
}

fn version_output(root: &Path, workspace: &Path, registry: &str) -> std::process::Output {
    version_command(root, workspace, registry).output().expect("run pacquet --version")
}

fn version_command(root: &Path, workspace: &Path, registry: &str) -> Command {
    use assert_cmd::cargo::CommandCargoExt as _;
    use pnpm_testing_utils_registry::command_env::CommandTestExt as _;
    let command = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .without_ambient_pnpm_config();

    test_command(command, root).with_env("PNPM_CONFIG_REGISTRY", registry).with_arg("--version")
}

fn pnpm_in(workspace: &Path) -> Command {
    use assert_cmd::cargo::CommandCargoExt as _;
    use pnpm_testing_utils_registry::command_env::CommandTestExt as _;
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .without_ambient_pnpm_config()
}

fn test_command(mut command: Command, root: &Path) -> Command {
    command = command
        .with_env("PNPM_HOME", root.join("pnpm-home"))
        .with_env("HOME", root)
        .with_env("XDG_CONFIG_HOME", root.join("xdg-config"))
        .without_env("COREPACK_ROOT")
        .without_env("pnpm_config_pm_on_fail")
        .without_env("PNPM_CONFIG_PM_ON_FAIL");
    command
}

// npm-style `pnpm version <bump|semver>`, ported from the upstream suites
// releasing/commands/test/version/index.test.ts and pnpm/test/version.ts.
// The spawned binary's stdout is a pipe, so reporter styling is plain text.

fn pacquet_version(workspace: &Path, args: &[&str]) -> std::process::Output {
    use assert_cmd::cargo::CommandCargoExt as _;
    let mut command = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .with_arg("version")
        .with_args(args);
    command.output().expect("run pacquet version")
}

fn write_manifest(dir: &Path, json: &str) {
    fs::write(dir.join("package.json"), json).expect("write package.json");
}

fn manifest_text(dir: &Path) -> String {
    fs::read_to_string(dir.join("package.json")).expect("read manifest")
}

fn manifest_version(dir: &Path) -> String {
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join("package.json")).expect("read manifest"))
            .expect("parse manifest");
    manifest
        .get("version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// `git init` plus the identity/signing config the commit and tag need.
fn init_git(dir: &Path) {
    for args in [
        vec!["init", "-q"],
        vec!["config", "user.email", "x@y.z"],
        vec!["config", "user.name", "xyz"],
        vec!["config", "commit.gpgSign", "false"],
        vec!["config", "tag.gpgSign", "false"],
    ] {
        let status = Command::new("git")
            .with_args(&args)
            .with_current_dir(dir)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} should succeed");
    }
}

fn git_commit_all(dir: &Path, message: &str) {
    for args in [vec!["add", "."], vec!["commit", "-q", "-m", message, "--no-gpg-sign"]] {
        let status = Command::new("git")
            .with_args(&args)
            .with_current_dir(dir)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} should succeed");
    }
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .with_args(args)
        .with_current_dir(dir)
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?} should succeed");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn stderr_of(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn invalid_bump_type_fails() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"1.0.0"}"#);

    for argument in ["invalid", "not-a-version"] {
        let output = pacquet_version(&workspace, &[argument]);
        assert!(!output.status.success(), "{argument} must fail");
        let stderr = stderr_of(&output);
        assert!(stderr.contains("ERR_PNPM_INVALID_VERSION_BUMP"), "{argument}: {stderr}");
    }
    drop(root);
}

#[test]
fn missing_bump_without_recursive_fails() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"1.0.0"}"#);

    let output = pacquet_version(&workspace, &[]);

    assert!(!output.status.success(), "a bare `pnpm version` must fail");
    let stderr = stderr_of(&output);
    assert!(stderr.contains("ERR_PNPM_INVALID_VERSION_BUMP"), "{stderr}");
    drop(root);
}

#[test]
fn bumps_major_minor_and_patch() {
    for (bump, expected) in [("major", "2.0.0"), ("minor", "1.3.0"), ("patch", "1.2.4")] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        write_manifest(&workspace, r#"{"name":"test-pkg","version":"1.2.3"}"#);

        let output = pacquet_version(&workspace, &[bump]);

        assert!(output.status.success(), "{bump}: {}", stderr_of(&output));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains(&format!("1.2.3 → {expected}")), "{bump}: {stdout}");
        assert_eq!(manifest_version(&workspace), expected, "{bump}");
        drop(root);
    }
}

#[test]
fn prerelease_bump_uses_the_preid() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"1.0.0"}"#);

    let output = pacquet_version(&workspace, &["prerelease", "--preid", "alpha"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1.0.0 → 1.0.1-alpha.0"),
        "{:?}",
        String::from_utf8_lossy(&output.stdout),
    );

    // An empty --preid means "no preid" (it is falsy to the TypeScript CLI's
    // semver.inc), so the prerelease starts at a bare `-0`, never `-.0`.
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"2.0.0"}"#);
    let output = pacquet_version(&workspace, &["prerelease", "--preid", ""]);
    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_eq!(manifest_version(&workspace), "2.0.1-0");
    drop(root);
}

#[test]
fn invalid_preid_leaves_the_version_unchanged() {
    let CommandTempCwd { workspace, root: _root, .. } = CommandTempCwd::init();
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"1.0.0"}"#);
    for id in ["foo/bar", "01", "rc..1", "rc+build"] {
        let output = pacquet_version(&workspace, &["prerelease", "--preid", id]);
        assert!(!output.status.success());
        assert!(stderr_of(&output).contains("ERR_PNPM_VERSION_BUMP_FAILED"));
        assert_eq!(manifest_version(&workspace), "1.0.0");
    }
}

#[test]
fn json_flag_reports_the_changes_as_json() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"1.0.0"}"#);

    let output = pacquet_version(&workspace, &["patch", "--json"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    let parsed: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&output.stdout).trim())
            .expect("stdout must be JSON");
    let entry = &parsed.as_array().expect("a JSON array")[0];
    assert_eq!(entry.get("name").and_then(serde_json::Value::as_str), Some("test-pkg"));
    assert_eq!(entry.get("currentVersion").and_then(serde_json::Value::as_str), Some("1.0.0"));
    assert_eq!(entry.get("newVersion").and_then(serde_json::Value::as_str), Some("1.0.1"));
    assert!(entry.get("manifestPath").is_none(), "manifestPath must not be reported");
    drop(root);
}

#[test]
fn explicit_versions_are_set_verbatim() {
    for (argument, expected) in [("0.0.0", "0.0.0"), ("2.0.0-beta.1", "2.0.0-beta.1")] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        write_manifest(&workspace, r#"{"name":"test-pkg","version":"1.2.3"}"#);

        let output = pacquet_version(&workspace, &[argument]);

        assert!(output.status.success(), "{argument}: {}", stderr_of(&output));
        assert_eq!(manifest_version(&workspace), expected, "{argument}");
        drop(root);
    }
}

#[test]
fn same_version_fails_unless_allowed() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"1.0.0"}"#);

    let output = pacquet_version(&workspace, &["1.0.0"]);
    assert!(!output.status.success(), "bumping to the same version must fail");
    let stderr = stderr_of(&output);
    assert!(stderr.contains("ERR_PNPM_VERSION_NOT_CHANGED"), "{stderr}");

    let output = pacquet_version(&workspace, &["1.0.0", "--allow-same-version"]);
    assert!(output.status.success(), "{}", stderr_of(&output));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1.0.0 → 1.0.0"),
        "{:?}",
        String::from_utf8_lossy(&output.stdout),
    );
    drop(root);
}

#[test]
fn manifest_without_name_or_version_has_no_packages_to_version() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, "{}");

    let output = pacquet_version(&workspace, &["patch"]);

    assert!(!output.status.success(), "an empty manifest must fail");
    let stderr = stderr_of(&output);
    assert!(stderr.contains("ERR_PNPM_NO_PACKAGES_TO_VERSION"), "{stderr}");
    drop(root);
}

#[test]
fn invalid_manifest_version_fails() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"not-a-version"}"#);

    let output = pacquet_version(&workspace, &["patch"]);

    assert!(!output.status.success(), "an invalid manifest version must fail");
    let stderr = stderr_of(&output);
    assert!(stderr.contains("ERR_PNPM_INVALID_VERSION"), "{stderr}");
    drop(root);
}

#[test]
fn loose_manifest_version_fails() {
    for version in ["1.2.0beta", "01.2.0", "1.2.0-01"] {
        let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
        write_manifest(&workspace, &format!(r#"{{"name":"test-pkg","version":"{version}"}}"#));

        let output = pacquet_version(&workspace, &["patch"]);

        assert!(!output.status.success(), "a loose manifest version {version:?} must fail");
        let stderr = stderr_of(&output);
        assert!(stderr.contains("ERR_PNPM_INVALID_VERSION"), "{stderr}");
        assert_eq!(manifest_version(&workspace), version);
        drop(root);
    }
}

#[test]
fn manifest_version_with_a_leading_v_is_bumped() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"v1.2.0"}"#);

    let output = pacquet_version(&workspace, &["patch"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_eq!(manifest_version(&workspace), "1.2.1");
    drop(root);
}

#[test]
fn lifecycle_scripts_run_in_order_around_the_bump() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let log_script = concat!(
        r#"node -e "require('fs').appendFileSync('lifecycle.log',"#,
        r#" process.env.npm_lifecycle_event + ':' + require('./package.json').version + '\n')""#,
    );
    write_manifest(
        &workspace,
        &serde_json::json!({
            "name": "test-pkg",
            "version": "1.0.0",
            "scripts": {
                "preversion": format!(r#"{log_script} && node -e "const p = require('./package.json'); p.description = 'from hook'; require('fs').writeFileSync('package.json', JSON.stringify(p))""#),
                "version": log_script,
                "postversion": log_script,
            },
        })
        .to_string(),
    );

    let output = pacquet_version(&workspace, &["patch"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    let log = fs::read_to_string(workspace.join("lifecycle.log")).expect("lifecycle log");
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(workspace.join("package.json")).unwrap()).unwrap();
    assert_eq!(manifest["description"], "from hook");
    assert_eq!(log, "preversion:1.0.0\nversion:1.0.1\npostversion:1.0.1\n");
    drop(root);
}

/// Every script gets the workspace root's `.bin` through `extraBinPaths`, so
/// only a non-root project shows which `.bin` its own scripts get.
#[test]
fn lifecycle_scripts_run_commands_from_the_configured_modules_dir() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages: ['pkg']\nmodulesDir: vendor\n")
        .expect("write pnpm-workspace.yaml");
    write_manifest(&workspace, r#"{"name":"root"}"#);
    let pkg = workspace.join("pkg");
    fs::create_dir_all(&pkg).expect("create pkg");
    write_manifest(&pkg, r#"{"name":"pkg","version":"1.0.0","scripts":{"version":"greet"}}"#);
    write_fake_bin(&pkg.join("vendor/.bin"), "greet", "configured");

    let output = pacquet_version(&pkg, &["patch", "--no-git-checks"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("configured"), "{stdout}");
    drop(root);
}

fn write_two_package_workspace(workspace: &Path) -> (PathBuf, PathBuf) {
    let pkg_a = workspace.join("packages").join("pkg-a");
    let pkg_b = workspace.join("packages").join("pkg-b");
    fs::create_dir_all(&pkg_a).expect("create pkg-a");
    fs::create_dir_all(&pkg_b).expect("create pkg-b");
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - \"packages/*\"\n")
        .expect("write pnpm-workspace.yaml");
    write_manifest(workspace, r#"{"name":"my-workspace"}"#);
    write_manifest(&pkg_a, r#"{"name":"pkg-a","version":"1.0.0"}"#);
    write_manifest(&pkg_b, r#"{"name":"pkg-b","version":"2.3.0"}"#);
    (pkg_a, pkg_b)
}

fn pacquet_recursive_version(workspace: &Path, args: &[&str]) -> std::process::Output {
    use assert_cmd::cargo::CommandCargoExt as _;
    let mut command = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .with_args(args);
    command.output().expect("run pacquet -r version")
}

#[test]
fn recursive_bumps_every_workspace_package() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let (pkg_a, pkg_b) = write_two_package_workspace(&workspace);

    let output =
        pacquet_recursive_version(&workspace, &["-r", "version", "minor", "--no-git-checks"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_eq!(manifest_version(&pkg_a), "1.1.0");
    assert_eq!(manifest_version(&pkg_b), "2.4.0");
    // The versionless workspace root is skipped, not failed on.
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("my-workspace"), "{stdout}");
    drop(root);
}

#[test]
fn recursive_loose_version_fails_before_any_package_is_bumped() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let (pkg_a, pkg_b) = write_two_package_workspace(&workspace);
    write_manifest(&pkg_b, r#"{"name":"pkg-b","version":"01.2.0"}"#);

    let output =
        pacquet_recursive_version(&workspace, &["-r", "version", "patch", "--no-git-checks"]);

    assert!(!output.status.success(), "a loose version in pkg-b must fail");
    let stderr = stderr_of(&output);
    assert!(stderr.contains("ERR_PNPM_INVALID_VERSION"), "{stderr}");
    assert_eq!(manifest_version(&pkg_a), "1.0.0", "pkg-a must not be bumped");
    assert_eq!(manifest_version(&pkg_b), "01.2.0");
    drop(root);
}

#[test]
fn recursive_filter_bumps_only_the_selected_package() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let (pkg_a, pkg_b) = write_two_package_workspace(&workspace);

    let output = pacquet_recursive_version(
        &workspace,
        &["-r", "--filter", "pkg-b", "version", "patch", "--no-git-checks"],
    );

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert_eq!(manifest_version(&pkg_a), "1.0.0");
    assert_eq!(manifest_version(&pkg_b), "2.3.1");
    drop(root);
}

#[test]
fn dry_run_reports_the_bump_without_writing_the_manifest() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"1.0.0"}"#);
    let manifest_before = manifest_text(&workspace);

    let output = pacquet_version(&workspace, &["patch", "--dry-run"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Version bump plan:"), "{stdout}");
    assert!(stdout.contains("1.0.0 → 1.0.1"), "{stdout}");
    assert_eq!(manifest_text(&workspace), manifest_before);
    drop(root);
}

#[test]
fn dry_run_leaves_every_workspace_manifest_untouched() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let (pkg_a, pkg_b) = write_two_package_workspace(&workspace);
    let manifests_before = [&workspace, &pkg_a, &pkg_b].map(|dir| manifest_text(dir));

    let output = pacquet_recursive_version(&workspace, &["-r", "version", "patch", "--dry-run"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("pkg-a: 1.0.0 → 1.0.1"), "{stdout}");
    assert!(stdout.contains("pkg-b: 2.3.0 → 2.3.1"), "{stdout}");
    assert_eq!([&workspace, &pkg_a, &pkg_b].map(|dir| manifest_text(dir)), manifests_before);
    drop(root);
}

/// The npm-style and change-intents forms share one command: a version
/// argument selects the npm-style bump even inside a workspace, and without
/// `--recursive` it touches only the current package, never the workspace
/// members and never the pending change intents.
#[test]
fn npm_style_bump_in_a_workspace_without_recursive_bumps_only_the_root() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let (pkg_a, pkg_b) = write_two_package_workspace(&workspace);
    write_manifest(&workspace, r#"{"name":"my-workspace","version":"1.0.0"}"#);
    fs::create_dir_all(workspace.join(".changeset")).expect("create .changeset");
    let intent = workspace.join(".changeset").join("calm-cats-smile.md");
    fs::write(&intent, "---\n\"pkg-a\": minor\n---\n\nA pending change intent.\n")
        .expect("write change intent");

    let output = pacquet_version(&workspace, &["patch", "--no-git-checks"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("my-workspace: 1.0.0 → 1.0.1"), "{stdout}");
    assert_eq!(manifest_version(&workspace), "1.0.1");
    // Workspace members are untouched without --recursive...
    assert_eq!(manifest_version(&pkg_a), "1.0.0");
    assert_eq!(manifest_version(&pkg_b), "2.3.0");
    // ...and the pending change intent is neither consumed nor deleted.
    assert!(intent.exists(), "the change intent must survive an npm-style bump");
    drop(root);
}

#[test]
fn help_describes_the_bump_forms_and_flags() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();

    let output = pacquet_version(&workspace, &["--help"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    for needle in [
        "major",
        "minor",
        "patch",
        "prerelease",
        "from-git",
        "--preid",
        "--allow-same-version",
        "--message",
        "--no-git-tag-version",
        "--no-commit-hooks",
        "--sign-git-tag",
        "--tag-version-prefix",
        "--json",
    ] {
        assert!(stdout.contains(needle), "help must mention {needle}:\n{stdout}");
    }
    drop(root);
}

#[test]
fn recursive_with_an_empty_selection_bumps_nothing() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let (pkg_a, pkg_b) = write_two_package_workspace(&workspace);

    let output = pacquet_recursive_version(
        &workspace,
        &[
            "-r",
            "--filter",
            "no-such-package",
            "version",
            "minor",
            "--no-git-checks",
            "--no-fail-if-no-match",
        ],
    );

    assert!(!output.status.success(), "an empty selection must fail");
    let stderr = stderr_of(&output);
    assert!(stderr.contains("ERR_PNPM_NO_PACKAGES_TO_VERSION"), "{stderr}");
    assert_eq!(manifest_version(&pkg_a), "1.0.0");
    assert_eq!(manifest_version(&pkg_b), "2.3.0");
    drop(root);
}

#[test]
fn recursive_skips_members_without_a_name_or_version() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let (pkg_a, pkg_b) = write_two_package_workspace(&workspace);
    write_manifest(&pkg_b, r#"{"private":true}"#);

    let output =
        pacquet_recursive_version(&workspace, &["-r", "version", "patch", "--no-git-checks"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("pkg-a"), "{stdout}");
    assert!(!stdout.contains("pkg-b"), "the versionless member must be skipped: {stdout}");
    assert_eq!(manifest_version(&pkg_a), "1.0.1");
    drop(root);
}

#[test]
fn version_json_outputs_release_details_in_json() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    init_git(&workspace);
    write_manifest(&workspace, r#"{"name":"test-pkg","version":"1.0.0"}"#);
    git_commit_all(&workspace, "init");

    let output = pacquet_version(&workspace, &["patch", "--json", "--no-git-tag-version"]);

    assert!(output.status.success(), "{}", stderr_of(&output));
    let parsed: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&output.stdout).trim())
            .expect("stdout must be JSON");
    let arr = parsed.as_array().expect("a JSON array");
    assert_eq!(arr.len(), 1, "expected exactly one release entry");
    let entry = &arr[0];
    assert_eq!(entry.get("name").and_then(serde_json::Value::as_str), Some("test-pkg"));
    assert_eq!(entry.get("currentVersion").and_then(serde_json::Value::as_str), Some("1.0.0"));
    assert_eq!(entry.get("newVersion").and_then(serde_json::Value::as_str), Some("1.0.1"));
    drop(root);
}

#[test]
fn version_recursive_json_prints_empty_array_when_no_pending_changes() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), r#"{"name":"root","version":"1.0.0"}"#)
        .expect("write package.json");
    fs::write(workspace.join("pnpm-workspace.yaml"), "packages:\n  - '.'\n")
        .expect("write pnpm-workspace.yaml");

    let output = test_command(pacquet, root.path())
        .with_current_dir(&workspace)
        .with_args(["version", "-r", "--json"])
        .output()
        .expect("run pacquet version -r --json");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "[]");

    drop(root);
}

#[test]
fn version_recursive_json_prints_applied_releases_when_pending_changes() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let (_pkg_a, _pkg_b) = write_two_package_workspace(&workspace);
    fs::create_dir_all(workspace.join(".changeset")).expect("create .changeset");
    let intent = workspace.join(".changeset").join("calm-cats-smile.md");
    fs::write(&intent, "---\n\"pkg-a\": minor\n---\n\nA pending change intent.\n")
        .expect("write change intent");

    let output = test_command(pacquet, root.path())
        .with_env("PACQUET_ASSUME_VERSIONS_PUBLISHED", "1")
        .with_current_dir(&workspace)
        .with_args(["version", "-r", "--json", "--no-git-checks"])
        .output()
        .expect("run pacquet version -r --json");
    assert!(output.status.success(), "{}", stderr_of(&output));

    let parsed: serde_json::Value =
        serde_json::from_str(String::from_utf8_lossy(&output.stdout).trim())
            .expect("stdout must be JSON");
    let arr = parsed.as_array().expect("a JSON array");
    assert_eq!(arr.len(), 1, "expected exactly one release entry");
    let entry = &arr[0];
    assert_eq!(entry.get("name").and_then(serde_json::Value::as_str), Some("pkg-a"));
    assert_eq!(entry.get("currentVersion").and_then(serde_json::Value::as_str), Some("1.0.0"));
    assert_eq!(entry.get("newVersion").and_then(serde_json::Value::as_str), Some("1.1.0"));

    drop(root);
}

/// Every spelling of the recursive dry run reported in
/// <https://github.com/pnpm/pnpm/issues/13271> reaches the release-plan
/// preview, and the preview is what the run without `--dry-run` applies.
#[test]
fn recursive_dry_run_previews_the_plan_without_applying_it() {
    let CommandTempCwd { root, workspace, .. } = CommandTempCwd::init();
    let (pkg_a, pkg_b) = write_two_package_workspace(&workspace);
    fs::create_dir_all(workspace.join(".changeset")).expect("create .changeset");
    for (file, intent) in [
        ("calm-cats-smile.md", "---\n\"pkg-a\": minor\n---\n\nA feature.\n"),
        ("brave-bats-clap.md", "---\n\"pkg-b\": patch\n---\n\nA fix.\n"),
    ] {
        fs::write(workspace.join(".changeset").join(file), intent).expect("write change intent");
    }
    let before = release_inputs(&workspace);

    for args in [
        ["version", "-r", "--dry-run"].as_slice(),
        ["version", "-r", "--no-git-checks", "--dry-run"].as_slice(),
        ["-r", "version", "--dry-run"].as_slice(),
        ["version", "-r", "--dry-run", "--filter", "pkg-a"].as_slice(),
    ] {
        let output = pacquet_version_assuming_published(&workspace, args);
        assert!(output.status.success(), "pnpm {args:?}:\n{}", stderr_of(&output));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("Release plan:"), "pnpm {args:?}: {stdout}");
        assert!(stdout.contains("pkg-a: 1.0.0 → 1.1.0"), "pnpm {args:?}: {stdout}");
        assert_eq!(
            stdout.contains("pkg-b: 2.3.0 → 2.3.1"),
            !args.contains(&"--filter"),
            "only the filtered plan leaves pkg-b out, pnpm {args:?}: {stdout}",
        );
        assert_eq!(release_inputs(&workspace), before, "pnpm {args:?} wrote to the workspace");
    }

    let applied =
        pacquet_version_assuming_published(&workspace, &["version", "-r", "--no-git-checks"]);
    assert!(applied.status.success(), "{}", stderr_of(&applied));
    let stdout = String::from_utf8_lossy(&applied.stdout);
    assert!(stdout.contains("pkg-a: 1.0.0 → 1.1.0"), "{stdout}");
    assert!(stdout.contains("pkg-b: 2.3.0 → 2.3.1"), "{stdout}");
    assert_eq!(manifest_version(&pkg_a), "1.1.0");
    assert_eq!(manifest_version(&pkg_b), "2.3.1");
    drop(root);
}

#[test]
fn version_bumps_package_yaml_manifest() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.yaml"), "name: pkg-yaml\nversion: 1.0.0\n")
        .expect("write package.yaml");
    let output = pacquet
        .with_args(["version", "patch", "--no-git-tag-version", "--no-git-checks"])
        .output()
        .expect("run pacquet version patch");
    assert!(output.status.success(), "pnpm version patch failed:\n{}", stderr_of(&output));
    let yaml = fs::read_to_string(workspace.join("package.yaml")).expect("read package.yaml");
    assert!(yaml.contains("version: 1.0.1"), "unexpected package.yaml: {yaml}");
    drop(root);
}

/// Everything `pnpm version -r` reads and rewrites (the workspace manifests
/// and the change intents) so a dry run can be held to leaving all of it
/// byte-identical.
fn release_inputs(workspace: &Path) -> BTreeMap<PathBuf, String> {
    let manifests = ["pkg-a", "pkg-b"]
        .map(|pkg| {
            workspace
                .join("packages")
                .join(pkg)
                .join("package.json")
        })
        .into_iter();
    let intents = fs::read_dir(workspace.join(".changeset"))
        .expect("read .changeset")
        .map(|entry| entry.expect("read a .changeset entry"))
        .map(|value| value.path());
    manifests
        .chain(intents)
        .map(|path| {
            let contents = fs::read_to_string(&path).expect("read a release input");
            (path, contents)
        })
        .collect()
}

/// `pnpm version -r` with the first-release probe stubbed out, so the release
/// plan is assembled without a registry round trip. The probe's own effect on
/// the plan is covered against the mock registry by the `first_release_probe_*`
/// tests in `change.rs`.
fn pacquet_version_assuming_published(workspace: &Path, args: &[&str]) -> std::process::Output {
    use assert_cmd::cargo::CommandCargoExt as _;
    let mut command = Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(workspace)
        .with_env("PACQUET_ASSUME_VERSIONS_PUBLISHED", "1")
        .with_args(args);
    command.output().expect("run pacquet version")
}

mod git;
mod release;
