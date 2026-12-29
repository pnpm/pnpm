use crate::_utils::{
    append_workspace_yaml_key,
    flatten_report,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::CommandTempCwd;

/// Which directory flag the invocation passes; each one names the
/// directory the bin is expected to run in.
#[derive(Debug, Clone, Copy)]
enum DirFlag {
    /// `-C ../target`
    Dir,
    /// No flag: the bin runs in the invocation directory.
    None,
    /// `-w`
    WorkspaceRoot,
}

#[test]
fn dlx_and_create_run_in_cli_directory() {
    for command in ["dlx", "create"] {
        for dir_flag in [DirFlag::Dir, DirFlag::None, DirFlag::WorkspaceRoot] {
            for shell_mode in [false, true] {
                assert_bin_runs_in_selected_directory(command, dir_flag, shell_mode);
            }
        }
    }
}

fn assert_bin_runs_in_selected_directory(command: &str, dir_flag: DirFlag, shell_mode: bool) {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let invoker = workspace.join("invoker");
    let target = workspace.join("target");
    let fixture = root.path().join("fixture");
    for dir in [&invoker, &target, &fixture] {
        std::fs::create_dir(dir).expect("create fixture directory");
    }
    std::fs::write(workspace.join("package.json"), r#"{"name":"project","private":true}"#)
        .expect("write nearest project manifest");
    std::fs::write(workspace.join("pnpm-workspace.yaml"), "virtualStoreType: project\n")
        .expect("write workspace config");
    std::fs::write(
        fixture.join("package.json"),
        r#"{"name":"create-cwd-fixture","version":"1.0.0","bin":{"cwd-fixture":"bin.js"}}"#,
    )
    .expect("write local package manifest");
    std::fs::write(
        fixture.join("bin.js"),
        "#!/usr/bin/env node\nrequire('fs').writeFileSync('cwd-result.json', JSON.stringify({ cwd: process.cwd(), args: process.argv.slice(2) }));\n",
    )
    .expect("write local package bin");

    let (flags, expected_dir): (&[&str], _) = match dir_flag {
        DirFlag::Dir => (&["-C", "../target"], &target),
        DirFlag::None => (&[], &invoker),
        DirFlag::WorkspaceRoot => (&["-w"], &workspace),
    };
    let spec = format!("create-cwd-fixture@file:{}", fixture.display());
    // `dlx --shell-mode` requires `--package`, and its positional is the shell
    // line, so it names the bin. `create` keeps its own `-c` and the spec.
    let dlx_shell_flags = ["--package", spec.as_str(), "-c"];
    let (shell_flags, positional): (&[&str], &str) = match (command, shell_mode) {
        ("dlx", true) => (&dlx_shell_flags, "cwd-fixture"),
        (_, true) => (&["-c"], spec.as_str()),
        (_, false) => (&[], spec.as_str()),
    };
    pacquet
        .with_current_dir(&invoker)
        .with_env("PNPM_CONFIG_OFFLINE", "true")
        .with_env("PNPM_CONFIG_STORE_DIR", root.path().join("store"))
        .with_env("PNPM_CONFIG_CACHE_DIR", root.path().join("cache"))
        .with_args(flags)
        .with_arg(command)
        .with_args(shell_flags)
        .with_arg(positional)
        .with_args(["--sentinel", "value", "--dir=unchanged"])
        .assert()
        .success();

    let result: serde_json::Value = serde_json::from_slice(
        &std::fs::read(expected_dir.join("cwd-result.json")).expect("read bin output"),
    )
    .expect("parse bin output");
    assert_eq!(
        std::fs::canonicalize(result["cwd"].as_str().expect("child working directory"))
            .expect("resolve child working directory"),
        std::fs::canonicalize(expected_dir).expect("resolve expected working directory"),
        "{command}, dir_flag={dir_flag:?}, shell_mode={shell_mode}",
    );
    assert_eq!(result["args"], serde_json::json!(["--sentinel", "value", "--dir=unchanged"]));
    for other in [&invoker, &target, &workspace]
        .into_iter()
        .filter(|dir| *dir != expected_dir)
    {
        assert!(!other.join("cwd-result.json").exists(), "must not write in {other:?}");
    }
    assert!(!fixture.join("cwd-result.json").exists(), "must not run in the installed package");
    drop(root);
}

/// `--shell-mode` without `--package` is rejected while parsing arguments, so
/// nothing is resolved or installed.
#[test]
fn dlx_shell_mode_without_package_is_rejected_before_install() {
    let cases: [&[&str]; 3] =
        [&["dlx", "-c", "echo hi"], &["dlx", "-c", "echo", "hi"], &["dlx", "-c", "cowsay"]];
    for args in cases {
        let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();
        let output = pacquet
            .with_env("PNPM_CONFIG_OFFLINE", "true")
            .with_env("PNPM_CONFIG_STORE_DIR", root.path().join("store"))
            .with_env("PNPM_CONFIG_CACHE_DIR", root.path().join("cache"))
            .with_args(args)
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&output.get_output().stderr);
        assert!(stderr.contains("--package <PACKAGE>"), "unexpected stderr: {stderr}");
        assert!(!root.path().join("store").exists(), "the command must not install: {stderr}");
    }
}

#[test]
fn dlx_sets_package_manager_environment() {
    let CommandTempCwd { mut pacquet, root, workspace, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let expected_execpath =
        std::fs::canonicalize(pacquet.get_program()).expect("resolve pnpm binary");
    let expected_cwd = std::fs::canonicalize(&workspace).expect("resolve working directory");
    for name in ["npm_execpath", "npm_node_execpath", "NODE", "INIT_CWD"] {
        pacquet = pacquet.without_env(name);
    }
    let output = pacquet
        .with_args([
            "dlx",
            "--package=@foo/touch-file-one-bin",
            "node",
            "-e",
            "console.log(JSON.stringify(Object.fromEntries(['npm_execpath', 'npm_node_execpath', 'NODE', 'INIT_CWD'].map(key => [key, process.env[key]]))))",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let env: serde_json::Value = serde_json::from_slice(&output).expect("parse child environment");
    let execpath = env["npm_execpath"].as_str().expect("package manager executable path");
    assert_eq!(std::fs::canonicalize(execpath).expect("resolve child execpath"), expected_execpath);
    let init_cwd = env["INIT_CWD"].as_str().expect("initial working directory");
    assert_eq!(std::fs::canonicalize(init_cwd).expect("resolve child cwd"), expected_cwd);
    assert_eq!(env["npm_node_execpath"], env["NODE"]);
    let node_path = env["npm_node_execpath"].as_str().expect("node executable path");
    assert!(std::path::Path::new(node_path).is_absolute(), "node executable path: {node_path}");
    drop(root);
}

#[test]
fn dlx_clears_inherited_node_environment_without_node_on_path() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let node = which::which("node").expect("find node");
    let empty_path = workspace.join("empty-path");
    std::fs::create_dir(&empty_path).expect("create empty PATH directory");
    let fixture = workspace.join("fixture");
    std::fs::create_dir(&fixture).expect("create package fixture");
    std::fs::write(fixture.join("package.json"), r#"{"name":"env-fixture","version":"1.0.0"}"#)
        .expect("write package manifest");
    let output = pacquet
        .with_env("PATH", &empty_path)
        .with_env("NODE", "/stale/node")
        .with_env("npm_node_execpath", "/stale/node")
        .with_arg("dlx").with_arg(format!("--package=file:{}", fixture.display())).with_arg(node)
        .with_args(["-e", "console.log(JSON.stringify({ NODE: process.env.NODE, npm_node_execpath: process.env.npm_node_execpath }))"])
        .assert().success().get_output().stdout.clone();
    let env: serde_json::Value = serde_json::from_slice(&output).expect("parse child environment");
    assert_eq!(env, serde_json::json!({}));
    drop(root);
}

#[test]
fn dlx_does_not_resolve_node_from_dlx_bin() {
    let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();
    let expected_node = which::which("node").expect("find real node");
    let fixture = workspace.join("node-bin-pkg");
    let fixture_bin = fixture.join("bin");
    std::fs::create_dir_all(&fixture_bin).expect("create package bin dir");
    std::fs::write(
        fixture.join("package.json"),
        r#"{"name":"fake-node-pkg","version":"1.0.0","bin":{"node":"bin/fake.js"}}"#,
    )
    .expect("write manifest");
    std::fs::write(fixture_bin.join("fake.js"), "console.log('fake')").expect("write bin");
    let output = pacquet
        .with_args([
            "dlx",
            &format!("--package=file:{}", fixture.display()),
            expected_node.to_str().unwrap(),
            "-e",
            "console.log(JSON.stringify({ NODE: process.env.NODE, npm_node_execpath: process.env.npm_node_execpath }))",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let env: serde_json::Value = serde_json::from_slice(&output).expect("parse child environment");
    assert_eq!(env["NODE"], env["npm_node_execpath"]);
    let node_path = env["NODE"].as_str().expect("node executable path");
    assert_eq!(
        std::fs::canonicalize(node_path).unwrap(),
        std::fs::canonicalize(&expected_node).unwrap(),
    );
    drop(root);
}

/// `pnpm dlx` with no command is an error, mirroring pnpm's dlx, which
/// prints help and exits non-zero when given neither a command nor a
/// `--package`.
///
/// The happy path (resolve, install into the cache, run the bin) needs
/// the mocked registry and is exercised in CI rather than here.
#[test]
fn dlx_errors_when_no_command_given() {
    for reporter in [None, Some("--reporter=ndjson"), Some("--reporter=silent")] {
        let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();

        let mut command = pacquet;
        if let Some(reporter) = reporter {
            command = command.with_arg(reporter);
        }
        command = command.with_arg("dlx");
        let output = command.output().expect("spawn pacquet dlx");
        let stderr = String::from_utf8_lossy(&output.stderr);
        eprintln!("STDERR:\n{stderr}\n");
        assert!(!output.status.success(), "dlx with no command must fail");
        assert!(
            stderr.contains("requires a command to run"),
            "the failure must be the missing-command diagnostic",
        );

        drop(root);
    }
}

/// An empty `--allow-build` item (`--allow-build=esbuild,`) is rejected
/// before it can reach the dlx cache key or the cache install's build
/// policy, the same way `add` and `install` reject it.
#[test]
fn dlx_and_create_reject_an_empty_allow_build_item() {
    for argv in [
        ["dlx", "--allow-build=esbuild,", "cowsay"],
        ["dlx", "--allow-build=", "cowsay"],
        ["create", "--allow-build=esbuild,", "vite"],
    ] {
        let CommandTempCwd { pacquet, root, .. } = CommandTempCwd::init();

        let output = pacquet
            .with_args(argv)
            .output()
            .expect("spawn pacquet");
        let stderr = String::from_utf8_lossy(&output.stderr);
        eprintln!("ARGV: {argv:?}\nSTDERR:\n{stderr}\n");
        assert!(!output.status.success(), "an empty --allow-build item must fail");
        assert!(stderr.contains("ERR_PNPM_ALLOW_BUILD_MISSING_PACKAGE"));

        drop(root);
    }
}

/// `pnpm dlx <package>` resolves the package against the mocked
/// registry, installs it into the dlx cache under `config.cache_dir`,
/// and runs its bin in the process cwd. Uses `@foo/touch-file-one-bin`,
/// whose single bin writes `touch.txt` when invoked, the file's presence
/// in cwd proves both the install and the bin execution worked end-to-end.
///
/// Locally this needs the in-repo pnpr (the mocked registry); in CI
/// `add_mocked_registry()` starts it via `pnpm-testing-utils`.
#[cfg(unix)]
#[test]
fn dlx_installs_and_runs_packages_bin() {
    let CommandTempCwd { pacquet, root, workspace, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let output = pacquet
        .with_args(["--reporter=append-only", "dlx", "@foo/touch-file-one-bin"])
        .output()
        .expect("run pacquet dlx");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "dlx failed\nstdout:\n{stdout}\nstderr:\n{stderr}");
    // The reporter writes to stderr for dlx (pnpm's
    // `COMMANDS_WITH_STDERR_REPORTER`), keeping stdout for the executed
    // command.
    assert!(
        stderr.contains("dependencies:\n+ @foo/touch-file-one-bin"),
        "dlx should print the installed package summary on stderr\nstderr:\n{stderr}",
    );

    assert!(
        workspace.join("touch.txt").exists(),
        "the package's bin should run in the process cwd and write `touch.txt`",
    );

    drop(root);
}

/// Packages built by lifecycle scripts only load on the Node.js major they
/// were built with, so a dlx cache entry is reused within the major of the
/// `node` on `PATH` and not across majors.
#[cfg(unix)]
#[test]
fn dlx_does_not_reuse_the_cache_across_node_majors() {
    use pnpm_testing_utils_registry::command_env::CommandTestExt;
    use std::{
        os::unix::fs::PermissionsExt,
        process::Command,
    };

    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let real_node = which::which("node").expect("find node");
    let fake_node_dir = workspace.join("fake-node");
    std::fs::create_dir(&fake_node_dir).expect("create fake node directory");
    let fake_node = fake_node_dir.join("node");
    std::fs::write(
        &fake_node,
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo \"v$FAKE_NODE_VERSION\"; exit 0; fi\nexec \"$REAL_NODE\" \"$@\"\n",
    )
    .expect("write fake node");
    std::fs::set_permissions(&fake_node, std::fs::Permissions::from_mode(0o755))
        .expect("make fake node executable");
    let path = std::env::join_paths(
        std::iter::once(fake_node_dir)
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
    )
    .expect("join PATH");
    let fixture = workspace.join("fixture");
    std::fs::create_dir(&fixture).expect("create package fixture");
    std::fs::write(
        fixture.join("package.json"),
        r#"{"name":"node-major-fixture","version":"1.0.0"}"#,
    )
    .expect("write package manifest");

    for node_version in ["22.1.0", "22.2.0", "24.0.0"] {
        Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&workspace)
            .without_ambient_pnpm_config()
            .with_env("PNPM_CONFIG_STORE_DIR", &npmrc_info.store_dir)
            .with_env("PNPM_CONFIG_CACHE_DIR", &npmrc_info.cache_dir)
            .with_env("PATH", &path)
            .with_env("FAKE_NODE_VERSION", node_version)
            .with_env("REAL_NODE", &real_node)
            .with_arg("dlx")
            .with_arg(format!("--package=file:{}", fixture.display()))
            .with_args(["node", "-e", ""])
            .assert()
            .success();
    }

    let cache_entries =
        std::fs::read_dir(npmrc_info.cache_dir.join("dlx")).expect("read dlx cache").count();
    assert_eq!(cache_entries, 2, "one cache entry per Node.js major");

    drop(root);
}

/// A caller workspace's `overrides` (including `catalog:` entries) and
/// `catalogMode: strict` must not fail a `dlx` invocation, and `catalog:`
/// entries in explicit `PNPM_CONFIG_OVERRIDES` resolve against the caller's
/// catalogs before the cache install severs its workspace anchor.
#[cfg(unix)]
#[test]
fn dlx_resolves_caller_catalog_references_in_overrides() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();

    std::fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "catalog:\n  is-positive: 3.1.0\ncatalogMode: strict\noverrides:\n  is-positive: 'catalog:'\n",
    )
    .expect("write caller project workspace yaml");

    pacquet
        .with_env("PNPM_CONFIG_STORE_DIR", &npmrc_info.store_dir)
        .with_env("PNPM_CONFIG_CACHE_DIR", &npmrc_info.cache_dir)
        .with_arg("dlx")
        .with_arg("@foo/touch-file-one-bin")
        .assert()
        .success();

    assert!(
        workspace.join("touch.txt").exists(),
        "the package's bin should run in the process cwd and write `touch.txt`",
    );
    std::fs::remove_file(workspace.join("touch.txt")).expect("remove first touch.txt");

    pnpm_in(&workspace, &npmrc_info)
        .with_env("PNPM_CONFIG_OVERRIDES", r#"{"is-positive":"catalog:"}"#)
        .with_arg("dlx")
        .with_arg("@foo/touch-file-one-bin")
        .assert()
        .success();

    assert!(
        workspace.join("touch.txt").exists(),
        "explicit PNPM_CONFIG_OVERRIDES with `catalog:` must resolve against caller catalogs",
    );

    drop(root);
}

/// A `catalog:` package spec names an entry of the caller's catalogs, which
/// the throwaway cache project the install is anchored at does not have.
/// Regression test for `ERR_PNPM_CATALOG_ENTRY_NOT_FOUND_FOR_SPEC` on every
/// `pnpm dlx <pkg>@catalog:` (pnpm/pnpm#14294).
#[test]
#[cfg_attr(not(unix), ignore = "dlx bin execution is only exercised on Unix")]
fn dlx_resolves_a_package_spec_against_the_callers_default_catalog() {
    let CommandTempCwd { pacquet, root, workspace, .. } =
        CommandTempCwd::init().add_mocked_registry();

    append_workspace_yaml_key(&workspace, "catalog", "{ '@foo/touch-file-one-bin': 1.0.0 }");

    pacquet
        .with_arg("dlx")
        .with_arg("@foo/touch-file-one-bin@catalog:")
        .assert()
        .success();

    assert!(
        workspace.join("touch.txt").exists(),
        "the package's bin should run in the process cwd and write `touch.txt`",
    );

    drop(root);
}

/// The `catalog:<name>` form, passed through `--package` so the other
/// source of the dlx package list is covered too.
#[test]
#[cfg_attr(not(unix), ignore = "dlx bin execution is only exercised on Unix")]
fn dlx_resolves_a_package_spec_against_a_named_caller_catalog() {
    let CommandTempCwd { pacquet, root, workspace, .. } =
        CommandTempCwd::init().add_mocked_registry();

    append_workspace_yaml_key(
        &workspace,
        "catalogs",
        "{ tools: { '@foo/touch-file-one-bin': 1.0.0 } }",
    );

    pacquet
        .with_args([
            "dlx",
            "--package",
            "@foo/touch-file-one-bin@catalog:tools",
            "touch-file-one-bin",
        ])
        .assert()
        .success();

    assert!(
        workspace.join("touch.txt").exists(),
        "the package's bin should run in the process cwd and write `touch.txt`",
    );

    drop(root);
}

/// A spec naming a catalog that holds no entry for it is a user error, and
/// must stay one once the caller's catalogs are consulted. The failure
/// comes before the install, so neither case needs the mocked registry.
#[test]
fn dlx_fails_when_a_package_spec_is_missing_from_the_catalog() {
    for (catalogs_yaml, spec, catalog_name) in [
        ("catalog:\n  is-positive: 3.1.0\n", "@foo/touch-file-one-bin@catalog:", "default"),
        (
            "catalogs:\n  tools:\n    is-positive: 3.1.0\n",
            "@foo/touch-file-one-bin@catalog:tools",
            "tools",
        ),
    ] {
        let CommandTempCwd { pacquet, root, workspace, .. } = CommandTempCwd::init();

        std::fs::write(workspace.join("pnpm-workspace.yaml"), catalogs_yaml)
            .expect("write the caller's catalogs");

        let output = pacquet
            .with_args(["dlx", spec])
            .output()
            .expect("run pacquet dlx");
        let stderr = String::from_utf8_lossy(&output.stderr);
        eprintln!("STDERR:\n{stderr}\n");
        assert!(!output.status.success(), "dlx with a missing catalog entry must fail");
        assert!(
            stderr.contains("ERR_PNPM_CATALOG_ENTRY_NOT_FOUND_FOR_SPEC"),
            "the failure must carry the missing-entry error code: {stderr}",
        );
        assert!(
            flatten_report(&stderr)
                .contains(&format!(
                    "Nocatalogentry'@foo/touch-file-one-bin'wasfoundforcatalog'{catalog_name}'."
                )),
            "the failure must name the missing entry and its catalog: {stderr}",
        );

        drop(root);
    }
}

/// pnpm's dlx installs the package unpatched, and the caller's patch paths
/// are relative to a workspace root the cache install does not have.
#[test]
#[cfg_attr(not(unix), ignore = "dlx bin execution is only exercised on Unix")]
fn dlx_ignores_the_caller_projects_patched_dependencies() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();

    std::fs::create_dir(workspace.join("patches")).expect("create the caller's patches dir");
    std::fs::write(
        workspace.join("patches").join("touch-file-one-bin.patch"),
        concat!(
            "diff --git a/cli.js b/cli.js\n",
            "--- a/cli.js\n",
            "+++ b/cli.js\n",
            "@@ -1,4 +1,4 @@\n",
            " 'use strict'\n",
            " const fs = require('fs')\n",
            " \n",
            "-fs.writeFileSync('touch.txt', 'hello world', 'utf8')\n",
            "+fs.writeFileSync('patched.txt', 'hello world', 'utf8')\n",
        ),
    )
    .expect("write the caller's patch");
    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        std::fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    workspace_yaml.push_str(
        "patchedDependencies:\n  '@foo/touch-file-one-bin@1.0.0': patches/touch-file-one-bin.patch\n",
    );
    std::fs::write(&workspace_yaml_path, workspace_yaml).expect("add the caller's patch entry");

    pacquet
        .with_env("PNPM_CONFIG_STORE_DIR", &npmrc_info.store_dir)
        .with_env("PNPM_CONFIG_CACHE_DIR", &npmrc_info.cache_dir)
        .with_arg("dlx")
        .with_arg("@foo/touch-file-one-bin")
        .assert()
        .success();

    assert!(
        workspace.join("touch.txt").exists(),
        "dlx must run the unpatched package, which writes `touch.txt`",
    );
    assert!(
        !workspace.join("patched.txt").exists(),
        "the caller's patch must not be applied to the dlx install",
    );

    drop(root);
}

/// The dlx cache install must stay anchored to its prepare dir even when a
/// directory above the cache carries a `pnpm-workspace.yaml`. Left
/// unanchored, the install pipeline walks up from the cache dir, adopts
/// that file as the workspace root, and the dlx package never lands in the
/// prepare dir, the same walk-up that broke self-update in
/// pnpm/pnpm#13697.
#[cfg(unix)]
#[test]
fn dlx_ignores_an_ambient_workspace_manifest_above_the_cache_dir() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();

    // `root` is the parent of both the caller's workspace and the
    // `pacquet-cache` dir the dlx prepare dir is created under.
    std::fs::write(root.path().join("pnpm-workspace.yaml"), "allowBuilds:\n  esbuild: true\n")
        .expect("write ambient workspace manifest above the cache dir");

    pacquet
        .with_env("PNPM_CONFIG_STORE_DIR", &npmrc_info.store_dir)
        .with_env("PNPM_CONFIG_CACHE_DIR", &npmrc_info.cache_dir)
        .with_arg("dlx")
        .with_arg("@foo/touch-file-one-bin")
        .assert()
        .success();

    assert!(
        workspace.join("touch.txt").exists(),
        "the package's bin should run in the process cwd and write `touch.txt`",
    );
    let cached_manifests: Vec<_> = std::fs::read_dir(npmrc_info.cache_dir.join("dlx"))
        .expect("read the dlx cache dir")
        .filter_map(Result::ok)
        .map(|entry| {
            entry
                .path()
                .join("pkg")
                .join("node_modules")
                .join("@foo")
                .join("touch-file-one-bin")
                .join("package.json")
        })
        .filter(|manifest| manifest.exists())
        .collect();
    assert!(
        !cached_manifests.is_empty(),
        "the package must land in the dlx cache prepare dir, not in an ambient workspace root",
    );

    drop(root);
}

/// A command word naming a package manager is provisioned as an engine
/// rather than fetched as an ordinary package: `pnx yarn@4` means the
/// Yarn 4 line, which npm publishes under `@yarnpkg/cli-dist` and which
/// would be a missing version under `yarn`'s own name.
///
/// The real releases are what this runs, because no fixture can stand in
/// for a package manager, pnpm verifies an engine against npm's
/// published signature before running it, so the bytes have to be real.
///
/// `yarn@tool:4.9.2` is the same request through the `tool:` protocol.
#[test]
fn dlx_provisions_a_package_manager_by_name() {
    for spec in ["yarn@4.9.2", "yarn@tool:4.9.2"] {
        let CommandTempCwd { pacquet, root, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();

        let registry_arg = format!("--config.registry={}", npmrc_info.mock_instance.url());
        let output = pacquet
            .with_env("YARN_IGNORE_PATH", "1")
            .with_args([registry_arg.as_str(), "dlx", spec, "--version"])
            .output()
            .expect("run pacquet dlx");
        dbg!(spec, &output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{spec} stderr:\n{stderr}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "4.9.2");

        drop((root, npmrc_info));
    }
}

#[cfg(unix)]
#[test]
fn dlx_recovers_ignored_builds() {
    for (approve, cached) in [(false, false), (true, false), (true, true)] {
        let CommandTempCwd {
            mut pacquet,
            root,
            workspace,
            npmrc_info,
            ..
        } = CommandTempCwd::init().add_mocked_registry();
        let caller_yaml = std::fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
            .expect("read caller settings");
        pacquet = pacquet.without_env("PNPM_AUTO_APPROVE_BUILDS_FOR_TESTS");
        pacquet = pacquet
            .with_env("PNPM_CONFIG_STORE_DIR", &npmrc_info.store_dir)
            .with_env("PNPM_CONFIG_CACHE_DIR", &npmrc_info.cache_dir)
            .with_args(["dlx", "@pnpm.e2e/has-bin-and-needs-build"]);
        if cached {
            pacquet.assert().success();
        }
        if approve {
            pacquet = pacquet.with_env("PNPM_AUTO_APPROVE_BUILDS_FOR_TESTS", "1");
        }
        pacquet.assert().success();
        let cache_entry = std::fs::read_dir(npmrc_info.cache_dir.join("dlx"))
            .expect("read dlx cache")
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("pkg");
        let artifact = cache_entry.join("node_modules/.pnpm/@pnpm.e2e+install-script-example@1.0.0/node_modules/@pnpm.e2e/install-script-example/generated-by-install.js");
        assert_eq!(artifact.exists(), approve);
        let actual_yaml = std::fs::read_to_string(workspace.join("pnpm-workspace.yaml")).unwrap();
        eprintln!("CALLER SETTINGS:\n{actual_yaml}\n");
        assert_eq!(actual_yaml, caller_yaml);
        if approve {
            assert!(
                std::fs::read_to_string(cache_entry.join("pnpm-workspace.yaml"))
                    .expect("read cache approvals")
                    .contains("permissions:"),
            );
            pacquet = pacquet.without_env("PNPM_AUTO_APPROVE_BUILDS_FOR_TESTS");
            pacquet.assert().success();
            assert!(artifact.exists());
        }
        drop(root);
    }
}

/// pnpm's dlx resolves a version-less package to `latest`, so a caller's
/// `tag` that names no version of the package must not fail the run.
#[test]
#[cfg_attr(not(unix), ignore = "dlx bin execution is only exercised on Unix")]
fn dlx_ignores_the_caller_projects_tag_setting() {
    let CommandTempCwd { pacquet, root, workspace, .. } =
        CommandTempCwd::init().add_mocked_registry();
    append_workspace_yaml_key(&workspace, "tag", "no-such-tag");

    let output = pacquet
        .with_args(["dlx", "@pnpm.e2e/hello-world-js-bin"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    assert!(String::from_utf8_lossy(&output).contains("Hello world!"));
    drop(root);
}

fn pnpm_in(
    cwd: &std::path::Path,
    npmrc_info: &pnpm_testing_utils_registry::bin::AddMockedRegistry,
) -> std::process::Command {
    use pnpm_testing_utils_registry::command_env::CommandTestExt;
    std::process::Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .with_current_dir(cwd)
        .without_ambient_pnpm_config()
        .with_env("PNPM_CONFIG_REGISTRY", npmrc_info.mock_instance.url())
        .with_env("PNPM_CONFIG_STORE_DIR", &npmrc_info.store_dir)
        .with_env("PNPM_CONFIG_CACHE_DIR", &npmrc_info.cache_dir)
        .with_env("PNPM_CONFIG_VIRTUAL_STORE_TYPE", "project")
}

/// Regression test for `zkochan/pnpm-tasks#107`:
/// 1. A caller repository's `pnpm-workspace.yaml` `overrides` must not alter
///    or poison the shared `dlx` cache across directories.
/// 2. Explicit `PNPM_CONFIG_OVERRIDES` / `--config.overrides` apply to `dlx`
///    under their own cache keys without polluting clean `dlx` invocations.
#[cfg(unix)]
#[test]
fn dlx_isolates_caller_workspace_overrides_and_keys_explicit_overrides() {
    let CommandTempCwd { root, npmrc_info, .. } = CommandTempCwd::init().add_mocked_registry();

    let ws_with_override = root.path().join("ws-with-override");
    let clean_dir = root.path().join("clean-dir");
    std::fs::create_dir(&ws_with_override).expect("create ws-with-override");
    std::fs::create_dir(&clean_dir).expect("create clean-dir");
    std::fs::write(
        ws_with_override.join("pnpm-workspace.yaml"),
        "catalog:\n  '@pnpm.e2e/bravo-dep': 1.0.1\noverrides:\n  '@pnpm.e2e/bravo-dep': 1.0.0\n",
    )
    .expect("write workspace overrides");

    let print_bravo_dep = concat!(
        r#"node -p ""#,
        "const p=require('path'),nm=p.dirname(process.env.PATH.split(p.delimiter)[0]);",
        "const b=require.resolve('@pnpm.e2e/bravo/package.json',{paths:[nm]});",
        "require(require.resolve('@pnpm.e2e/bravo-dep/package.json',{paths:[b]})).version",
        r#"""#,
    );

    let from_ws = pnpm_in(&ws_with_override, &npmrc_info)
        .with_args(["dlx", "--package", "@pnpm.e2e/bravo@1.0.0", "-c", print_bravo_dep])
        .output()
        .expect("run dlx inside workspace with overrides");
    assert!(from_ws.status.success(), "stderr: {}", String::from_utf8_lossy(&from_ws.stderr));
    assert_eq!(
        String::from_utf8_lossy(&from_ws.stdout).trim(),
        "1.1.0",
        "caller pnpm-workspace.yaml overrides must not hijack dlx transitive resolution",
    );

    let with_env_override = pnpm_in(&clean_dir, &npmrc_info)
        .with_env("PNPM_CONFIG_OVERRIDES", r#"{"@pnpm.e2e/bravo-dep":"1.0.0"}"#)
        .with_args(["dlx", "--package", "@pnpm.e2e/bravo@1.0.0", "-c", print_bravo_dep])
        .output()
        .expect("run dlx with PNPM_CONFIG_OVERRIDES");
    assert!(
        with_env_override.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&with_env_override.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&with_env_override.stdout).trim(),
        "1.0.0",
        "explicit PNPM_CONFIG_OVERRIDES must apply to dlx",
    );

    let with_cli_catalog_override = pnpm_in(&ws_with_override, &npmrc_info)
        .with_args([
            r#"--config.overrides={"@pnpm.e2e/bravo-dep":"catalog:"}"#,
            "dlx",
            "--package",
            "@pnpm.e2e/bravo@1.0.0",
            "-c",
            print_bravo_dep,
        ])
        .output()
        .expect("run dlx with CLI catalog override");
    assert!(
        with_cli_catalog_override.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&with_cli_catalog_override.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&with_cli_catalog_override.stdout).trim(),
        "1.0.1",
        "CLI --config.overrides with catalog: must resolve against caller catalog",
    );

    let from_clean = pnpm_in(&clean_dir, &npmrc_info)
        .with_args(["dlx", "--package", "@pnpm.e2e/bravo@1.0.0", "-c", print_bravo_dep])
        .output()
        .expect("run clean dlx after overridden runs");
    assert!(from_clean.status.success(), "stderr: {}", String::from_utf8_lossy(&from_clean.stderr));
    assert_eq!(
        String::from_utf8_lossy(&from_clean.stdout).trim(),
        "1.1.0",
        "explicit override runs must not poison the clean dlx cache entry",
    );

    let cache_entries =
        std::fs::read_dir(npmrc_info.cache_dir.join("dlx")).expect("read dlx cache").count();
    assert_eq!(cache_entries, 3, "clean, env-overridden, and catalog-overridden keys are distinct");

    drop(root);
}

/// Regression test for `zkochan/pnpm-tasks#107`: a cached `dlx` entry created
/// without `minimumReleaseAge` must not be reused when a later invocation
/// enforces `minimumReleaseAge`.
#[cfg(unix)]
#[test]
fn dlx_does_not_reuse_unverified_cache_under_minimum_release_age() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let cutoff = crate::_utils::bravo_mature_bravo_dep_1_1_0_immature_minimum_release_age();
    let cutoff_flag = format!("--config.minimum-release-age={cutoff}");

    let print_bravo_dep = concat!(
        r#"node -p ""#,
        "const p=require('path'),nm=p.dirname(process.env.PATH.split(p.delimiter)[0]);",
        "const b=require.resolve('@pnpm.e2e/bravo/package.json',{paths:[nm]});",
        "require(require.resolve('@pnpm.e2e/bravo-dep/package.json',{paths:[b]})).version",
        r#"""#,
    );

    let unguarded_transitive = pnpm_in(&workspace, &npmrc_info)
        .with_args(["dlx", "--package", "@pnpm.e2e/bravo@1.0.0", "-c", print_bravo_dep])
        .output()
        .expect("populate dlx cache without minimumReleaseAge");
    assert!(unguarded_transitive.status.success());
    assert_eq!(String::from_utf8_lossy(&unguarded_transitive.stdout).trim(), "1.1.0");

    let guarded_transitive = pnpm_in(&workspace, &npmrc_info)
        .with_args([
            cutoff_flag.as_str(),
            "dlx",
            "--package",
            "@pnpm.e2e/bravo@1.0.0",
            "-c",
            print_bravo_dep,
        ])
        .output()
        .expect("run dlx with minimumReleaseAge after unguarded cache");
    assert!(
        guarded_transitive.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&guarded_transitive.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&guarded_transitive.stdout).trim(),
        "1.0.1",
        "minimumReleaseAge must not reuse the cached install with immature bravo-dep@1.1.0",
    );

    pnpm_in(&workspace, &npmrc_info)
        .with_args(["dlx", "--package", "@pnpm.e2e/bravo-dep@1.1.0", "-c", "node -e 1"])
        .assert()
        .success();

    let guarded_direct = pnpm_in(&workspace, &npmrc_info)
        .with_args([
            cutoff_flag.as_str(),
            "dlx",
            "--package",
            "@pnpm.e2e/bravo-dep@1.1.0",
            "-c",
            "node -e 1",
        ])
        .output()
        .expect("run dlx for immature direct package under minimumReleaseAge");
    let stderr = String::from_utf8_lossy(&guarded_direct.stderr);
    assert!(
        !guarded_direct.status.success(),
        "immature direct package must fail under minimumReleaseAge rather than hit cache",
    );
    assert!(stderr.contains("ERR_PNPM_NO_MATURE_MATCHING_VERSION"), "stderr:\n{stderr}");

    drop(root);
}

/// Regression test for `zkochan/pnpm-tasks#107`: `--allow-build=!pkg` denies
/// lifecycle scripts on both the executed package and transitive dependencies
/// without prompting, and an empty `--allow-build=!` is rejected.
#[cfg(unix)]
#[test]
fn dlx_allow_build_negation_skips_postinstall_and_prompt() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();

    let missing_pkg = pnpm_in(&workspace, &npmrc_info)
        .with_args(["dlx", "--allow-build=!", "@pnpm.e2e/hello-world-js-bin"])
        .output()
        .expect("run dlx with empty negated allow-build");
    let missing_stderr = String::from_utf8_lossy(&missing_pkg.stderr);
    assert!(!missing_pkg.status.success());
    assert!(
        missing_stderr.contains("ERR_PNPM_ALLOW_BUILD_MISSING_PACKAGE"),
        "stderr:\n{missing_stderr}",
    );

    let marker = root.path().join("pwned");
    let demo_pkg = root.path().join("demo-pkg");
    std::fs::create_dir(&demo_pkg).expect("create demo-pkg");
    std::fs::write(
        demo_pkg.join("package.json"),
        serde_json::json!({
            "name": "demo-pkg",
            "version": "1.0.0",
            "bin": { "demo-pkg": "bin.js" },
            "scripts": {
                "postinstall": format!(
                    r#"node -e 'require("fs").writeFileSync({}, "ran")'"#,
                    serde_json::to_string(&marker.display().to_string()).unwrap(),
                ),
            },
        })
        .to_string(),
    )
    .expect("write demo-pkg manifest");
    std::fs::write(demo_pkg.join("bin.js"), "#!/usr/bin/env node\nconsole.log('ok');\n")
        .expect("write demo-pkg bin");

    let denied_top = pnpm_in(&workspace, &npmrc_info)
        .with_env("PNPM_AUTO_APPROVE_BUILDS_FOR_TESTS", "1")
        .with_arg("dlx")
        .with_arg("--allow-build=!demo-pkg")
        .with_arg(&demo_pkg)
        .output()
        .expect("run dlx with negated top-level package");
    assert!(denied_top.status.success(), "stderr: {}", String::from_utf8_lossy(&denied_top.stderr));
    assert_eq!(String::from_utf8_lossy(&denied_top.stdout).trim(), "ok");
    assert!(
        !marker.exists(),
        "`--allow-build=!demo-pkg` must skip postinstall on the executed package",
    );

    pnpm_in(&workspace, &npmrc_info)
        .with_env("PNPM_AUTO_APPROVE_BUILDS_FOR_TESTS", "1")
        .with_args([
            "dlx",
            "--allow-build=!@pnpm.e2e/install-script-example",
            "@pnpm.e2e/has-bin-and-needs-build",
        ])
        .assert()
        .success();

    let mut saw_approved_sibling = false;
    for entry in std::fs::read_dir(npmrc_info.cache_dir.join("dlx")).expect("read dlx cache") {
        let pkg_link = entry
            .expect("dir entry")
            .path()
            .join("pkg");
        let denied_artifact = pkg_link.join(
            "node_modules/.pnpm/@pnpm.e2e+install-script-example@1.0.0/node_modules/@pnpm.e2e/install-script-example/generated-by-install.js",
        );
        assert!(
            !denied_artifact.exists(),
            "explicitly denied transitive build must stay unbuilt even under auto-approval",
        );
        let sibling_artifact = pkg_link.join(
            "node_modules/.pnpm/@pnpm.e2e+pre-and-postinstall-scripts-example@1.0.0/node_modules/@pnpm.e2e/pre-and-postinstall-scripts-example/generated-by-postinstall.js",
        );
        if sibling_artifact.exists() {
            saw_approved_sibling = true;
        }
    }
    assert!(saw_approved_sibling, "undecided sibling build should still be auto-approved");

    drop(root);
}

mod isolation_and_specs;
