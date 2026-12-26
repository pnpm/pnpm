//! Integration tests for `pnpm ignored-builds`, `approve-builds`, and
//! `rebuild`: a dependency whose build was ignored is listed by
//! `ignored-builds`, approved by `approve-builds` (which writes
//! `permissions` and re-runs the build), and re-run by `rebuild`.

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    git_repo::GitRepoFixture,
};
use std::{
    fmt::Write as _,
    fs,
    path::Path,
    process::Command,
};

/// The install marker the `@pnpm.e2e/install-script-example` package's
/// `install` lifecycle script writes when it runs.
const INSTALL_MARKER: &str = "node_modules/.pnpm/@pnpm.e2e+install-script-example@1.0.0\
     /node_modules/@pnpm.e2e/install-script-example/generated-by-install.js";

#[test]
fn approve_builds_requires_an_exact_file_selector() {
    let harness = CommandTempCwd::init();
    let package = harness.root.path().join("fixture");
    fs::create_dir(&package).expect("create file dependency");
    fs::write(
        package.join("package.json"),
        r#"{"name":"fixture","version":"1.0.0","scripts":{"postinstall":"node build.cjs"}}"#,
    )
    .expect("write dependency manifest");
    fs::write(package.join("build.cjs"), "require('node:fs').writeFileSync('built', '')")
        .expect("write dependency build script");
    fs::write(
        harness.workspace.join("package.json"),
        r#"{"dependencies":{"fixture":"file:../fixture"}}"#,
    )
    .expect("write project manifest");
    let settings = harness.workspace.join("pnpm-workspace.yaml");
    fs::write(&settings, "virtualStoreType: project\n").expect("write settings");
    pacquet(&harness.workspace)
        .with_arg("install")
        .assert()
        .failure();
    let original_settings = fs::read(&settings).expect("read settings after install");
    let rejected = pacquet(&harness.workspace)
        .with_args(["approve-builds", "fixture"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&rejected.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_APPROVE_BUILDS_EXACT_SELECTOR_REQUIRED"), "{stderr}");
    assert!(stderr.contains("fixture@file:../fixture"), "{stderr}");
    assert_eq!(fs::read(&settings).expect("read settings after rejection"), original_settings);
    pacquet(&harness.workspace)
        .with_args(["approve-builds", "fixture@file:../fixture"])
        .assert()
        .success();
    assert!(harness.workspace.join("node_modules/fixture/built").is_file());
}

/// A bare name cannot identify a git-hosted artifact either, so
/// `approve-builds` must name the exact pending selector here too.
#[test]
fn approve_builds_requires_an_exact_git_selector() {
    let harness = CommandTempCwd::init();
    let repo = GitRepoFixture::init(harness.root.path(), "gitbuild");
    repo.write_file(
        "package.json",
        r#"{"name":"gitbuild","version":"1.0.0","scripts":{"postinstall":"node build.cjs"}}"#,
    );
    repo.write_file("build.cjs", "require('node:fs').writeFileSync('built', '')");
    let spec = repo.git_url_at(&repo.commit("init"));
    let selector = format!("gitbuild@{spec}");
    fs::write(
        harness.workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "gitbuild": spec } }).to_string(),
    )
    .expect("write project manifest");
    let settings = harness.workspace.join("pnpm-workspace.yaml");
    fs::write(&settings, "virtualStoreType: project\n").expect("write settings");
    pacquet(&harness.workspace)
        .with_arg("install")
        .assert()
        .failure();
    let original_settings = fs::read(&settings).expect("read settings after install");
    let rejected = pacquet(&harness.workspace)
        .with_args(["approve-builds", "gitbuild"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&rejected.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_APPROVE_BUILDS_EXACT_SELECTOR_REQUIRED"), "{stderr}");
    assert!(stderr.contains(&selector), "{stderr}");
    assert_eq!(fs::read(&settings).expect("read settings after rejection"), original_settings);
    pacquet(&harness.workspace)
        .with_args(["approve-builds", &selector])
        .assert()
        .success();
    assert!(harness.workspace.join("node_modules/gitbuild/built").is_file());
}

#[cfg(unix)]
#[test]
fn rebuild_refreshes_the_interpreter_of_a_replaced_bin() {
    assert_rebuild_refreshes_replaced_bin("isolated", false);
}

#[cfg(unix)]
#[test]
fn rebuild_refreshes_the_interpreter_of_a_replaced_bin_with_hoisted_linker() {
    assert_rebuild_refreshes_replaced_bin("hoisted", false);
}

#[cfg(unix)]
#[test]
fn rebuild_refreshes_nested_hoisted_bins_before_a_dependent_build() {
    assert_rebuild_refreshes_replaced_bin("hoisted", true);
}

#[cfg(unix)]
#[test]
fn install_and_rebuild_refresh_privately_hoisted_bins_for_transitive_dependents() {
    let harness = CommandTempCwd::init();
    write_replaced_bin_fixture(harness.root.path());
    let middle = harness.root.path().join("middle");
    fs::create_dir(&middle).expect("create middle dependency");
    fs::write(
        middle.join("package.json"),
        r#"{"name":"middle","version":"1.0.0","dependencies":{"replaced-bin":"file:../package"}}"#,
    )
    .expect("write middle manifest");
    let parent = harness.root.path().join("parent");
    fs::create_dir(&parent).expect("create parent dependency");
    fs::write(
        parent.join("package.json"),
        r#"{"name":"parent","version":"1.0.0","dependencies":{"middle":"file:../middle"},"scripts":{"postinstall":"tool > parent-built"}}"#,
    )
    .expect("write parent manifest");
    fs::write(
        harness.workspace.join("package.json"),
        r#"{"dependencies":{"parent":"file:../parent"}}"#,
    )
    .expect("write project manifest");
    fs::write(
        harness.workspace.join("pnpm-workspace.yaml"),
        "nodeLinker: isolated\nvirtualStoreType: project\nextendNodePath: false\npreferSymlinkedExecutables: false\nallowBuilds:\n  'replaced-bin@file:../package': true\n  'parent@file:../parent': true\n",
    )
    .expect("write build policy");

    pacquet(&harness.workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    Command::new(harness.workspace.join("node_modules/.pnpm/node_modules/.bin/tool"))
        .assert()
        .success()
        .stdout("placeholder\n");

    pacquet(&harness.workspace)
        .with_arg("rebuild")
        .assert()
        .success();
    Command::new(harness.workspace.join("node_modules/.pnpm/node_modules/.bin/tool"))
        .assert()
        .success()
        .stdout("built binary\n");
    assert_eq!(
        fs::read_to_string(harness.workspace.join("node_modules/parent/parent-built")).unwrap(),
        "built binary\n",
    );

    fs::remove_dir_all(harness.workspace.join("node_modules")).expect("remove node_modules");
    pacquet(&harness.workspace)
        .with_arg("install")
        .assert()
        .success();

    Command::new(harness.workspace.join("node_modules/.pnpm/node_modules/.bin/tool"))
        .assert()
        .success()
        .stdout("built binary\n");
    assert_eq!(
        fs::read_to_string(harness.workspace.join("node_modules/parent/parent-built")).unwrap(),
        "built binary\n",
    );
}

#[cfg(unix)]
fn write_replaced_bin_fixture(root: &Path) {
    let package = root.join("package");
    fs::create_dir(&package).expect("create dependency");
    fs::write(package.join("tool"), "#!/usr/bin/env node\nconsole.log('placeholder')\n")
        .expect("write placeholder");
    fs::write(
        package.join("build.cjs"),
        r#"require('fs').writeFileSync('tool', '#!/bin/sh\nprintf \"built binary\\n\"\n')"#,
    )
    .expect("write lifecycle script");
    let manifest = serde_json::json!({
        "name": "replaced-bin", "version": "1.0.0", "bin": { "tool": "tool" },
        "scripts": { "postinstall": "node build.cjs" }
    });
    fs::write(package.join("package.json"), manifest.to_string())
        .expect("write dependency manifest");
}

#[cfg(unix)]
fn assert_rebuild_refreshes_replaced_bin(linker: &str, nested: bool) {
    let harness = CommandTempCwd::init();
    write_replaced_bin_fixture(harness.root.path());
    let parent = harness.root.path().join("parent");
    fs::create_dir(&parent).expect("create parent dependency");
    fs::write(
        parent.join("package.json"),
        r#"{"name":"parent","version":"1.0.0","dependencies":{"replaced-bin":"file:../package"},"scripts":{"postinstall":"tool > parent-built"}}"#,
    )
    .expect("write parent manifest");
    fs::write(
        harness.workspace.join("package.json"),
        if nested {
            r#"{"dependencies":{"parent":"file:../parent"}}"#
        } else {
            r#"{"dependencies":{"replaced-bin":"file:../package","parent":"file:../parent"}}"#
        },
    )
    .expect("write project manifest");
    fs::write(
        harness.workspace.join("pnpm-workspace.yaml"),
        format!("nodeLinker: {linker}\n{}virtualStoreType: project\nextendNodePath: false\npreferSymlinkedExecutables: false\nallowBuilds:\n  'replaced-bin@file:../package': true\n  'parent@file:../parent': true\n", if nested { "hoistingLimits: dependencies\n" } else { "" }),
    )
    .expect("write build policy");
    pacquet(&harness.workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    let initial_bin = harness.workspace.join(if nested {
        "node_modules/parent/node_modules/.bin/tool"
    } else {
        "node_modules/.bin/tool"
    });
    assert!(fs::symlink_metadata(&initial_bin).expect("inspect initial bin").is_file());
    if nested {
        assert!(harness.workspace.join("node_modules/parent/node_modules/replaced-bin").is_dir());
        assert!(!harness.workspace.join("node_modules/replaced-bin").exists());
        Command::new(harness.workspace.join("node_modules/parent/node_modules/.bin/tool"))
            .assert()
            .success()
            .stdout("placeholder\n");
    }
    pacquet(&harness.workspace)
        .with_args(["rebuild"])
        .assert()
        .success();
    if !nested {
        pacquet(&harness.workspace)
            .with_args(["exec", "tool"])
            .assert()
            .success()
            .stdout("built binary\n");
    }
    assert_eq!(
        fs::read_to_string(harness.workspace.join("node_modules/parent/parent-built")).unwrap(),
        "built binary\n",
    );
    if linker == "isolated" || nested {
        Command::new(harness.workspace.join("node_modules/parent/node_modules/.bin/tool"))
            .assert()
            .success()
            .stdout("built binary\n");
    }
}

/// Append `strictDepBuilds: false` so an install that intentionally leaves
/// a build ignored completes instead of failing with
/// `ERR_PNPM_IGNORED_BUILDS`.
fn disable_strict_dep_builds(workspace: &Path) {
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = match fs::read_to_string(&yaml_path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => panic!("read pnpm-workspace.yaml: {err}"),
    };
    if !yaml.is_empty() && !yaml.ends_with('\n') {
        yaml.push('\n');
    }
    writeln!(yaml, "strictDepBuilds: false").expect("format strictDepBuilds");
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");
}

/// A fresh `pacquet` command rooted at `workspace` (each `assert_cmd`
/// `Command` is single-use, so sequential steps build their own).
fn pacquet(workspace: &Path) -> Command {
    Command::cargo_bin("pnpm").expect("find the pnpm binary").with_current_dir(workspace)
}

/// `pacquet` on a pseudo-terminal outside CI, where a person is there to
/// answer for the run.
#[cfg(unix)]
fn pnpm_in_terminal(workspace: &Path) -> Command {
    let pacquet = pacquet(workspace);
    Command::new("python3")
        .with_env("CI", "false")
        .with_arg("-c")
        .with_arg(include_str!("../fixtures/terminal_prompt.py"))
        .with_arg(pacquet.get_program())
        .with_current_dir(workspace)
}

/// Set up a workspace that depends on `@pnpm.e2e/install-script-example`
/// with its build not in `allowBuilds`.
fn workspace_with_unapproved_build() -> (CommandTempCwd<AddMockedRegistry>, std::path::PathBuf) {
    let harness = CommandTempCwd::init().add_mocked_registry();
    let workspace = harness.workspace.clone();

    let package_json = serde_json::json!({
        "dependencies": { "@pnpm.e2e/install-script-example": "1.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");
    disable_strict_dep_builds(&workspace);
    (harness, workspace)
}

/// Install the workspace from [`workspace_with_unapproved_build`] with its
/// build ignored.
fn install_with_ignored_build() -> (CommandTempCwd<AddMockedRegistry>, std::path::PathBuf) {
    let (harness, workspace) = workspace_with_unapproved_build();

    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(
        !workspace.join(INSTALL_MARKER).exists(),
        "the build must be ignored on the initial install",
    );
    (harness, workspace)
}

fn stdout_of(command: assert_cmd::assert::Assert) -> String {
    String::from_utf8(
        command
            .success()
            .get_output()
            .stdout
            .clone(),
    )
    .expect("utf-8 stdout")
}

#[test]
fn ignored_builds_lists_the_blocked_dependency() {
    let (harness, workspace) = install_with_ignored_build();

    let output = stdout_of(pacquet(&workspace).with_arg("ignored-builds").assert());
    assert!(output.contains("Awaiting approval:"), "output: {output}");
    assert!(output.contains("@pnpm.e2e/install-script-example"), "output: {output}");

    drop(harness);
}

/// A workspace whose `allowBuilds` holds placeholder entries stays usable:
/// the config still loads, and the undecided package is reported as
/// awaiting approval, not denied.
#[test]
fn allow_builds_placeholder_does_not_block_commands() {
    let (harness, workspace) = install_with_ignored_build();

    // Write the blocked package in the quoted spelling pnpm scaffolds and
    // add a second undecided entry.
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read yaml");
    writeln!(
        yaml,
        "allowBuilds:\n  \"@pnpm.e2e/install-script-example\": set this to true or false\n  \
         other-pkg: set this to true or false",
    )
    .expect("format allowBuilds");
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");

    let output = stdout_of(pacquet(&workspace).with_arg("ignored-builds").assert());
    assert!(output.contains("Awaiting approval:"), "output: {output}");
    assert!(output.contains("@pnpm.e2e/install-script-example"), "output: {output}");
    assert!(!output.contains("Denied:"), "an undecided entry is not an explicit denial: {output}");

    // Deciding a package moves its placeholder from `allowBuilds` to
    // `permissions` while leaving unrelated placeholders alone.
    pacquet(&workspace)
        .with_args(["approve-builds", "@pnpm.e2e/install-script-example"])
        .assert()
        .success();
    let yaml = fs::read_to_string(&yaml_path).expect("read yaml");
    assert!(
        yaml.contains("\"@pnpm.e2e/install-script-example\":\n    build: true")
            && !yaml.contains(r#""@pnpm.e2e/install-script-example": set this to true or false"#),
        "the decided entry moves cleanly to permissions: {yaml}",
    );
    // A package the approval didn't name keeps its placeholder, even
    // though an undecided entry never reaches `Config::allow_builds`.
    assert!(
        yaml.contains("other-pkg: set this to true or false"),
        "an unrelated undecided entry survives: {yaml}",
    );

    drop(harness);
}

/// The install that blocks a build leaves the user a line to edit
/// instead of making them recall the `allowBuilds` shape. The
/// placeholder is not a decision, so the package stays blocked and a
/// rerun must neither duplicate the entry nor fail to load the config.
#[cfg(unix)]
#[test]
fn install_scaffolds_an_allow_builds_entry_for_the_blocked_build() {
    let (harness, workspace) = workspace_with_unapproved_build();
    pnpm_in_terminal(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml"))
        .expect("read pnpm-workspace.yaml");
    assert!(
        yaml.contains(
            "permissions:\n  '@pnpm.e2e/install-script-example':\n    build: set this to true or false",
        ),
        "yaml: {yaml}",
    );

    pnpm_in_terminal(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("reread"),
        yaml,
        "a rerun must not rewrite the scaffold",
    );
    assert!(
        !workspace.join(INSTALL_MARKER).exists(),
        "an undecided placeholder must not allow the build",
    );

    drop(harness);
}

/// Nobody is at the terminal to edit a placeholder in CI or under a
/// dependency-update bot, and it would land in the committed workspace
/// manifest: such a run leaves the manifest alone
/// ([pnpm/pnpm#11574](https://github.com/pnpm/pnpm/issues/11574)).
#[test]
fn non_interactive_install_does_not_scaffold_allow_builds() {
    let (harness, workspace) = workspace_with_unapproved_build();
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let before = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");

    pacquet(&workspace)
        .with_env("CI", "false")
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(&yaml_path).expect("reread pnpm-workspace.yaml"),
        before,
        "an install without a terminal must not scaffold allowBuilds",
    );
    assert!(!workspace.join(INSTALL_MARKER).exists(), "the build must still be ignored");

    drop(harness);
}

#[cfg(unix)]
#[test]
fn ci_install_on_a_terminal_does_not_scaffold_allow_builds() {
    let (harness, workspace) = workspace_with_unapproved_build();
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let before = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");

    pnpm_in_terminal(&workspace)
        .with_env("CI", "true")
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(
        fs::read_to_string(&yaml_path).expect("reread pnpm-workspace.yaml"),
        before,
        "an install in CI must not scaffold allowBuilds",
    );

    drop(harness);
}

#[cfg(unix)]
#[test]
fn install_scaffolds_allow_builds_in_discovered_workspace_with_project_lockfiles() {
    let harness = CommandTempCwd::init().add_mocked_registry();
    let workspace = harness.workspace.clone();
    let project = workspace.join("packages/app");
    fs::create_dir_all(&project).expect("create workspace project");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nsharedWorkspaceLockfile: false\nstrictDepBuilds: false\n",
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(
        project.join("package.json"),
        serde_json::json!({
            "dependencies": { "@pnpm.e2e/install-script-example": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write project package.json");

    pnpm_in_terminal(&project)
        .with_arg("install")
        .assert()
        .success();

    let yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace manifest");
    assert!(
        yaml.contains(
            "permissions:\n  '@pnpm.e2e/install-script-example':\n    build: set this to true or false",
        ),
        "workspace manifest receives the scaffold: {yaml}",
    );
    assert!(
        !project.join("pnpm-workspace.yaml").exists(),
        "install must not create a nested workspace manifest",
    );

    drop(harness);
}

#[test]
fn approve_builds_with_args_runs_the_build() {
    let (harness, workspace) = install_with_ignored_build();

    pacquet(&workspace)
        .with_args(["approve-builds", "@pnpm.e2e/install-script-example"])
        .assert()
        .success();

    assert!(
        workspace.join(INSTALL_MARKER).exists(),
        "approving the build must run its install script",
    );

    let yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read yaml");
    assert!(
        yaml.contains("permissions:")
            && yaml.contains("'@pnpm.e2e/install-script-example':\n    build: true"),
        "build permission written: {yaml}",
    );

    let output = stdout_of(pacquet(&workspace).with_arg("ignored-builds").assert());
    assert!(
        !output.contains("Awaiting approval:"),
        "the approved build no longer awaits approval: {output}",
    );
    assert!(!output.contains("Granted:"), "ignored-builds omits granted builds: {output}");

    drop(harness);
}

#[test]
fn approve_builds_runs_the_build_with_ndjson_and_silent_reporters() {
    for reporter in ["--reporter=ndjson", "--reporter=silent"] {
        let (harness, workspace) = install_with_ignored_build();

        pacquet(&workspace)
            .with_args([reporter, "approve-builds", "@pnpm.e2e/install-script-example"])
            .assert()
            .success();

        assert!(
            workspace.join(INSTALL_MARKER).exists(),
            "approving the build under {reporter} must run its install script",
        );

        drop(harness);
    }
}

#[test]
fn approve_builds_deny_keeps_the_build_ignored() {
    let (harness, workspace) = install_with_ignored_build();

    pacquet(&workspace)
        .with_args(["approve-builds", "!@pnpm.e2e/install-script-example"])
        .assert()
        .success();

    assert!(
        !workspace.join(INSTALL_MARKER).exists(),
        "denying the build must not run its install script",
    );

    let output = stdout_of(pacquet(&workspace).with_arg("ignored-builds").assert());
    assert!(
        output.contains("Denied:\n  @pnpm.e2e/install-script-example  build"),
        "the denied build is listed as denied: {output}",
    );

    drop(harness);
}

/// Install a project of a `sharedWorkspaceLockfile: false` workspace from
/// its own directory, with the build of `@pnpm.e2e/install-script-example`
/// ignored. Returns the harness, the workspace root, and the project dir.
fn install_project_with_its_own_lockfile()
-> (CommandTempCwd<AddMockedRegistry>, std::path::PathBuf, std::path::PathBuf) {
    let harness = CommandTempCwd::init().add_mocked_registry();
    let workspace = harness.workspace.clone();
    let project = workspace.join("packages/app");
    fs::create_dir_all(&project).expect("create workspace project");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "packages:\n  - packages/*\nsharedWorkspaceLockfile: false\nstrictDepBuilds: false\nvirtualStoreType: project\n",
    )
    .expect("write pnpm-workspace.yaml");
    fs::write(workspace.join("package.json"), r#"{ "name": "root", "private": true }"#)
        .expect("write root package.json");
    fs::write(
        project.join("package.json"),
        serde_json::json!({ "dependencies": { INSTALL: "1.0.0" } }).to_string(),
    )
    .expect("write project package.json");

    pacquet(&project)
        .with_arg("install")
        .assert()
        .success();
    assert!(!project.join(INSTALL_MARKER).exists(), "the build must be ignored on install");
    (harness, workspace, project)
}

#[test]
fn ignored_builds_in_a_project_with_its_own_lockfile_lists_the_blocked_dependency() {
    let (harness, _workspace, project) = install_project_with_its_own_lockfile();

    let output = stdout_of(pacquet(&project).with_arg("ignored-builds").assert());
    assert!(output.contains(INSTALL), "output: {output}");

    drop(harness);
}

#[test]
fn approve_builds_in_a_project_with_its_own_lockfile_runs_the_build() {
    let (harness, workspace, project) = install_project_with_its_own_lockfile();

    pacquet(&project)
        .with_args(["approve-builds", INSTALL])
        .assert()
        .success();

    assert!(project.join(INSTALL_MARKER).exists(), "the project's build must run");
    assert!(!workspace.join("node_modules/.pnpm").exists(), "no virtual store at the root");
    assert_eq!(
        build_permissions(&workspace),
        std::collections::BTreeMap::from([(INSTALL.to_string(), true)]),
    );

    drop(harness);
}

#[test]
fn rebuild_in_a_project_with_its_own_lockfile_rebuilds_its_dependencies() {
    let (harness, workspace, project) = install_project_with_its_own_lockfile();
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    writeln!(yaml, "allowBuilds:\n  '{INSTALL}': true").expect("format allowBuilds");
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");

    pacquet(&project)
        .with_arg("rebuild")
        .assert()
        .success();

    assert!(project.join(INSTALL_MARKER).exists(), "the project's build must run");
    assert!(!workspace.join("node_modules/.pnpm").exists(), "no virtual store at the root");

    drop(harness);
}

#[test]
fn approve_builds_with_nothing_pending_reports_so() {
    let harness = CommandTempCwd::init().add_mocked_registry();
    let workspace = harness.workspace.clone();
    fs::write(workspace.join("package.json"), "{}").expect("write package.json");
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let output = stdout_of(pacquet(&workspace).with_arg("approve-builds").assert());
    assert!(output.contains("There are no packages awaiting approval"), "output: {output}");

    drop(harness);
}

/// Pre-emptive denial: `!<pkg>` is recorded even when the package is not
/// installed yet, with a warning that the package is not awaiting approval
/// so a typo stays visible.
#[test]
fn approve_builds_denies_a_package_that_is_not_installed_yet() {
    let harness = CommandTempCwd::init().add_mocked_registry();
    let workspace = harness.workspace.clone();
    fs::write(workspace.join("package.json"), "{}").expect("write package.json");
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let deny_install = format!("!{INSTALL}");
    let output = stdout_of(
        pacquet(&workspace)
            .with_args(["approve-builds", &deny_install])
            .assert(),
    );
    assert!(
        output.contains(&format!("The following packages are not awaiting approval: {INSTALL}")),
        "output: {output}",
    );
    assert_eq!(
        build_permissions(&workspace),
        std::collections::BTreeMap::from([(INSTALL.to_string(), false)]),
    );

    drop(harness);
}

#[test]
fn approve_builds_rejects_an_argument_that_names_no_package() {
    let CommandTempCwd { workspace, root, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), "{}").expect("write package.json");

    let assert = pacquet(&workspace)
        .with_args(["approve-builds", "!"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
    assert!(stderr.contains("ERR_PNPM_APPROVE_BUILDS_MISSING_PACKAGE"), "stderr: {stderr}");
    assert!(!workspace.join("pnpm-workspace.yaml").exists(), "a rejected run persists nothing");

    drop(root);
}

#[test]
fn rebuild_reruns_an_approved_build() {
    let (harness, workspace) = install_with_ignored_build();

    // Approve via `allowBuilds` and run the build once.
    pacquet(&workspace)
        .with_args(["approve-builds", "@pnpm.e2e/install-script-example"])
        .assert()
        .success();
    let marker = workspace.join(INSTALL_MARKER);
    assert!(marker.exists(), "approve-builds must have run the build");

    // Delete the marker and rebuild: the script must run again.
    fs::remove_file(&marker).expect("remove install marker");
    pacquet(&workspace)
        .with_args(["rebuild", "@pnpm.e2e/install-script-example"])
        .assert()
        .success();
    assert!(marker.exists(), "rebuild must re-run the install script");

    drop(harness);
}

#[test]
fn rebuild_runs_with_ndjson_and_silent_reporters() {
    for reporter in ["--reporter=ndjson", "--reporter=silent"] {
        let harness = CommandTempCwd::init().add_mocked_registry();
        let workspace = harness.workspace.clone();
        fs::write(workspace.join("package.json"), "{}").expect("write package.json");
        pacquet(&workspace)
            .with_arg("install")
            .assert()
            .success();

        pacquet(&workspace)
            .with_args([reporter, "rebuild"])
            .assert()
            .success();

        drop(harness);
    }
}

/// Package names of the two build-script fixtures used by the multi-dep tests.
const PREPOST: &str = "@pnpm.e2e/pre-and-postinstall-scripts-example";
const INSTALL: &str = "@pnpm.e2e/install-script-example";

/// The postinstall marker the `@pnpm.e2e/pre-and-postinstall-scripts-example`
/// package writes when its build runs.
const PREPOST_MARKER: &str = "node_modules/.pnpm/@pnpm.e2e+pre-and-postinstall-scripts-example@1.0.0\
     /node_modules/@pnpm.e2e/pre-and-postinstall-scripts-example/generated-by-postinstall.js";

/// Install both build-script fixtures with their builds ignored (neither in
/// `allowBuilds`).
fn install_two_with_ignored_builds() -> (CommandTempCwd<AddMockedRegistry>, std::path::PathBuf) {
    let (harness, workspace) = install_prepost_with_ignored_build_and(INSTALL);
    assert!(!workspace.join(INSTALL_MARKER).exists(), "install build must be ignored initially");
    (harness, workspace)
}

/// Install the pre/postinstall fixture, with its build ignored, alongside
/// `other_dependency`.
fn install_prepost_with_ignored_build_and(
    other_dependency: &str,
) -> (CommandTempCwd<AddMockedRegistry>, std::path::PathBuf) {
    let harness = CommandTempCwd::init().add_mocked_registry();
    let workspace = harness.workspace.clone();

    let package_json = serde_json::json!({
        "dependencies": { PREPOST: "1.0.0", other_dependency: "1.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");
    disable_strict_dep_builds(&workspace);

    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(!workspace.join(PREPOST_MARKER).exists(), "prepost build must be ignored initially");
    (harness, workspace)
}

fn assert_prepost_approvable_after_removing(workspace: &Path, removed: &str) {
    pacquet(workspace)
        .with_args(["remove", removed])
        .assert()
        .success();

    let output = stdout_of(pacquet(workspace).with_arg("ignored-builds").assert());
    assert!(output.contains(PREPOST), "the remaining package stays pending: {output}");
    assert!(!output.contains(removed), "the removed package must not stay pending: {output}");

    pacquet(workspace)
        .with_args(["approve-builds", "--all"])
        .assert()
        .success();

    assert!(workspace.join(PREPOST_MARKER).exists(), "remaining package built under --all");
    assert_eq!(
        build_permissions(workspace).get(PREPOST),
        Some(&true),
        "remaining package approval persisted",
    );
}

#[test]
fn approve_builds_works_after_removing_an_unrelated_dependency() {
    let (harness, workspace) = install_two_with_ignored_builds();

    assert_prepost_approvable_after_removing(&workspace, INSTALL);
    assert!(!workspace.join(INSTALL_MARKER).exists(), "removed package was not rebuilt");

    drop(harness);
}

#[test]
fn approve_builds_works_after_removing_dependency_without_scripts() {
    let (harness, workspace) = install_prepost_with_ignored_build_and("is-positive");

    assert_prepost_approvable_after_removing(&workspace, "is-positive");

    drop(harness);
}

#[test]
fn approve_builds_works_after_adding_another_dependency() {
    let harness = CommandTempCwd::init().add_mocked_registry();
    let workspace = harness.workspace.clone();
    let package_json = serde_json::json!({ "dependencies": { PREPOST: "1.0.0" } });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");
    disable_strict_dep_builds(&workspace);
    pacquet(&workspace)
        .with_arg("install")
        .assert()
        .success();

    pacquet(&workspace)
        .with_args(["add", "is-positive@1.0.0"])
        .assert()
        .success();
    let output = stdout_of(pacquet(&workspace).with_arg("ignored-builds").assert());
    assert!(output.contains(PREPOST), "first package stays pending: {output}");
    assert!(!output.contains("is-positive"), "package without scripts is not pending: {output}");

    pacquet(&workspace)
        .with_args(["add", &format!("{INSTALL}@1.0.0")])
        .assert()
        .success();
    let output = stdout_of(pacquet(&workspace).with_arg("ignored-builds").assert());
    assert!(output.contains(PREPOST), "first package stays pending: {output}");
    assert!(output.contains(INSTALL), "second package is also pending: {output}");

    pacquet(&workspace)
        .with_args(["approve-builds", "--all"])
        .assert()
        .success();
    assert!(workspace.join(PREPOST_MARKER).exists(), "first package built under --all");
    assert!(workspace.join(INSTALL_MARKER).exists(), "second package built under --all");
    let recorded = build_permissions(&workspace);
    assert_eq!(recorded.get(PREPOST), Some(&true), "first package approval persisted");
    assert_eq!(recorded.get(INSTALL), Some(&true), "second package approval persisted");
    drop(harness);
}

/// The decided build permissions. An install scaffolds an
/// undecided placeholder for every build it blocked, which is a prompt to
/// edit rather than a decision, so it is dropped here exactly as the
/// config drops it.
fn build_permissions(workspace: &Path) -> std::collections::BTreeMap<String, bool> {
    #[derive(serde::Deserialize)]
    struct PackagePermissions {
        build: Option<bool>,
    }
    #[derive(serde::Deserialize)]
    struct Manifest {
        #[serde(default)]
        permissions: std::collections::BTreeMap<String, PackagePermissions>,
    }
    let text = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read yaml");
    serde_saphyr::from_str::<Manifest>(&text)
        .expect("parse yaml")
        .permissions
        .into_iter()
        .filter_map(|(name, permissions)| Some((name, permissions.build?)))
        .collect()
}

fn allow_builds(workspace: &Path) -> std::collections::BTreeMap<String, bool> {
    #[derive(serde::Deserialize)]
    struct Manifest {
        #[serde(rename = "allowBuilds", default)]
        allow_builds: std::collections::BTreeMap<String, serde_json::Value>,
    }
    let text = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read yaml");
    serde_saphyr::from_str::<Manifest>(&text)
        .expect("parse yaml")
        .allow_builds
        .into_iter()
        .filter_map(|(name, value)| Some((name, value.as_bool()?)))
        .collect()
}

/// Seed an existing `allowBuilds: { name: true }` entry in the manifest,
/// merging into an existing block rather than starting a second one
/// (which YAML rejects as a duplicate key).
fn seed_allow_build(workspace: &Path, name: &str) {
    const BLOCK: &str = "allowBuilds:\n";
    let path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&path).unwrap_or_default();
    let entry = format!("  '{name}': true\n");
    if let Some(block_start) = yaml.find(BLOCK) {
        yaml.insert_str(block_start + BLOCK.len(), &entry);
    } else {
        if !yaml.is_empty() && !yaml.ends_with('\n') {
            yaml.push('\n');
        }
        write!(yaml, "{BLOCK}{entry}").expect("format allowBuilds");
    }
    fs::write(&path, yaml).expect("write pnpm-workspace.yaml");
}

#[test]
fn approve_builds_all_flag_builds_everything() {
    let (harness, workspace) = install_two_with_ignored_builds();

    pacquet(&workspace)
        .with_args(["approve-builds", "--all"])
        .assert()
        .success();

    assert!(workspace.join(PREPOST_MARKER).exists(), "prepost built under --all");
    assert!(workspace.join(INSTALL_MARKER).exists(), "install built under --all");
    assert_eq!(
        build_permissions(&workspace),
        std::collections::BTreeMap::from([
            (INSTALL.to_string(), true),
            (PREPOST.to_string(), true),
        ]),
    );

    drop(harness);
}

#[test]
fn approve_builds_approves_and_denies_via_positional_args() {
    let (harness, workspace) = install_two_with_ignored_builds();

    let deny_install = format!("!{INSTALL}");
    pacquet(&workspace)
        .with_args(["approve-builds", PREPOST, deny_install.as_str()])
        .assert()
        .success();

    assert!(workspace.join(PREPOST_MARKER).exists(), "approved package built");
    assert!(!workspace.join(INSTALL_MARKER).exists(), "denied package not built");
    assert_eq!(
        build_permissions(&workspace),
        std::collections::BTreeMap::from([
            (INSTALL.to_string(), false),
            (PREPOST.to_string(), true),
        ]),
    );

    drop(harness);
}

#[test]
fn approve_builds_deny_only_keeps_other_pending() {
    let (harness, workspace) = install_two_with_ignored_builds();

    let deny_install = format!("!{INSTALL}");
    pacquet(&workspace)
        .with_args(["approve-builds", deny_install.as_str()])
        .assert()
        .success();

    // Only the denied package is decided; the other stays pending.
    assert_eq!(
        build_permissions(&workspace),
        std::collections::BTreeMap::from([(INSTALL.to_string(), false)]),
    );

    let output = stdout_of(pacquet(&workspace).with_arg("ignored-builds").assert());
    let (denied, pending) =
        output.split_once("Awaiting approval:").expect("pending section present");
    assert!(pending.contains(PREPOST), "the undecided package stays pending: {output}");
    assert!(denied.contains(INSTALL), "the denied package is listed as denied: {output}");

    drop(harness);
}

#[test]
fn approve_builds_preserves_existing_allow_builds_entries() {
    let (harness, workspace) = install_two_with_ignored_builds();
    seed_allow_build(&workspace, "@pnpm.e2e/existing-package");

    pacquet(&workspace)
        .with_args(["approve-builds", PREPOST])
        .assert()
        .success();

    let legacy = allow_builds(&workspace);
    assert_eq!(legacy.get("@pnpm.e2e/existing-package"), Some(&true), "existing entry kept");
    assert!(!legacy.contains_key(PREPOST), "approved entry moved from allowBuilds");
    assert!(!legacy.contains_key(INSTALL), "unmentioned package not touched: {legacy:?}");
    let builds = build_permissions(&workspace);
    assert_eq!(builds.get(PREPOST), Some(&true), "approved package recorded");
    assert!(!builds.contains_key(INSTALL), "unmentioned package not touched: {builds:?}");

    drop(harness);
}

#[test]
fn approve_builds_clears_legacy_build_settings() {
    let (harness, workspace) = install_two_with_ignored_builds();

    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    yaml.push_str(concat!(
        "onlyBuiltDependencies:\n  - esbuild\n",
        "onlyBuiltDependenciesFile: allowed.json\n",
        "neverBuiltDependencies:\n  - fsevents\n",
        "ignoredBuiltDependencies:\n  - nan\n",
    ));
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");

    pacquet(&workspace)
        .with_args(["approve-builds", PREPOST])
        .assert()
        .success();

    let yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    for key in [
        "onlyBuiltDependencies",
        "onlyBuiltDependenciesFile",
        "neverBuiltDependencies",
        "ignoredBuiltDependencies",
    ] {
        assert!(!yaml.contains(key), "legacy setting {key} must be cleared: {yaml}");
    }
    assert_eq!(
        build_permissions(&workspace).get(PREPOST),
        Some(&true),
        "approved package recorded",
    );

    drop(harness);
}

#[test]
fn approve_builds_all_with_args_is_rejected() {
    let CommandTempCwd { workspace, root, .. } = CommandTempCwd::init();
    fs::write(workspace.join("package.json"), "{}").expect("write package.json");

    let assert = pacquet(&workspace)
        .with_args(["approve-builds", "--all", "foo"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
    assert!(stderr.contains("ERR_PNPM_APPROVE_BUILDS_ALL_WITH_ARGS"), "stderr: {stderr}");

    drop(root);
}
/// `--ignore-workspace` disowns the workspace manifest, so the install
/// must not write the `allowBuilds` scaffold into one, even on a terminal.
#[cfg(unix)]
#[test]
fn ignore_workspace_skips_the_allow_builds_scaffold() {
    let harness = CommandTempCwd::init().add_mocked_registry();
    let workspace = harness.workspace.clone();
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": { "@pnpm.e2e/install-script-example": "1.0.0" },
        })
        .to_string(),
    )
    .expect("write package.json");
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let before = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");

    pnpm_in_terminal(&workspace)
        .with_arg("--ignore-workspace")
        // The run reads no workspace manifest, so the settings the
        // harness put there (the test store and cache, and the relaxed
        // build policy that keeps a blocked build from failing the
        // install) have to come from the environment instead.
        .with_env("PNPM_CONFIG_STRICT_DEP_BUILDS", "false")
        .with_env("PNPM_CONFIG_STORE_DIR", &harness.npmrc_info.store_dir)
        .with_env("PNPM_CONFIG_CACHE_DIR", &harness.npmrc_info.cache_dir)
        .with_arg("install")
        .assert()
        .success();

    assert!(
        workspace.join("node_modules/@pnpm.e2e/install-script-example").exists(),
        "the dependency must actually have been installed",
    );
    assert!(
        !workspace.join(INSTALL_MARKER).exists(),
        "the build must still be ignored on the initial install",
    );
    assert_eq!(
        fs::read_to_string(&yaml_path).expect("reread pnpm-workspace.yaml"),
        before,
        "--ignore-workspace must not scaffold allowBuilds into the workspace manifest",
    );

    drop(harness);
}

#[test]
fn permissions_approval_rebuilds_the_selected_dependency() {
    let (harness, workspace) = install_with_ignored_build();
    let marker = workspace.join(INSTALL_MARKER);
    assert!(!marker.exists());
    pacquet(&workspace)
        .with_args(["permissions", "approve", "@pnpm.e2e/install-script-example"])
        .assert()
        .success();
    assert!(marker.exists(), "permissions approval must run the install script");
    let modules = pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(
        &workspace.join("node_modules"),
    )
    .expect("read .modules.yaml")
    .expect(".modules.yaml exists");
    assert!(modules.pending_builds.is_empty(), "{:?}", modules.pending_builds);
    drop(harness);
}

mod non_interactive;
mod shared_files;

#[test]
fn permissions_check_finds_a_build_deferred_by_ignore_scripts() {
    let (harness, workspace) = workspace_with_unapproved_build();
    pacquet(&workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();

    let output = pacquet(&workspace)
        .with_args(["permissions", "check"])
        .assert()
        .failure()
        .get_output()
        .clone();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("@pnpm.e2e/install-script-example"), "{stdout}");

    pacquet(&workspace)
        .with_args(["approve", "--all"])
        .assert()
        .success();
    assert!(workspace.join(INSTALL_MARKER).exists(), "approval must run the deferred build");
    pacquet(&workspace)
        .with_args(["permissions", "check"])
        .assert()
        .success();

    drop(harness);
}

#[test]
fn a_named_approval_runs_a_build_deferred_by_ignore_scripts() {
    let (harness, workspace) = workspace_with_unapproved_build();
    pacquet(&workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();

    pacquet(&workspace)
        .with_args(["approve", "@pnpm.e2e/install-script-example"])
        .assert()
        .success();
    assert!(workspace.join(INSTALL_MARKER).exists(), "approval must run the deferred build");

    drop(harness);
}

#[test]
fn a_skills_only_approval_does_not_look_for_deferred_builds() {
    let (harness, workspace) = workspace_with_unapproved_build();
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    fs::write(&yaml_path, format!("{yaml}skills:\n  dirs: []\n")).expect("turn agent skills off");
    pacquet(&workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    fs::write(workspace.join("node_modules/.pnpm/lock.yaml"), "{").expect("break the lockfile");

    pacquet(&workspace)
        .with_args(["approve", "--all", "--capability=build"])
        .assert()
        .failure();
    let skills_only = pacquet(&workspace)
        .with_args(["approve", "--all", "--capability=skills"])
        .assert();
    assert!(stdout_of(skills_only).contains("There are no packages awaiting approval"));

    drop(harness);
}

#[test]
fn a_denial_is_saved_next_to_a_deferred_build_and_an_unreadable_lockfile() {
    let (harness, workspace) = workspace_with_unapproved_build();
    pacquet(&workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    fs::write(workspace.join("node_modules/.pnpm/lock.yaml"), "{").expect("break the lockfile");

    pacquet(&workspace)
        .with_args(["approve", "--capability=build", &format!("!{INSTALL}")])
        .assert()
        .success();
    assert_eq!(
        build_permissions(&workspace),
        std::collections::BTreeMap::from([(INSTALL.to_string(), false)]),
    );

    drop(harness);
}

#[test]
fn permissions_check_covers_every_project_with_its_own_lockfile() {
    let (harness, workspace, project) = install_project_with_its_own_lockfile();
    let sibling = workspace.join("packages/clean");
    fs::create_dir_all(&sibling).expect("create the sibling project");
    fs::write(sibling.join("package.json"), r#"{ "name": "clean" }"#)
        .expect("write the sibling package.json");

    let check = |dir: &Path, args: &[&str]| {
        pacquet(dir)
            .with_args(args)
            .with_args(["permissions", "check"])
            .assert()
    };
    let output = check(&workspace, &[])
        .failure()
        .get_output()
        .clone();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("Packages awaiting approval in packages/app:\n  {INSTALL}")),
        "{stdout}",
    );
    assert!(!stdout.contains("packages/clean"), "{stdout}");
    check(&project, &[]).failure();
    check(&sibling, &[]).success();
    check(&sibling, &["-r"]).failure();
    check(&workspace, &["--filter=clean"]).success();
    check(&workspace, &["--config.recursive-install=false"]).failure();

    pacquet(&project)
        .with_args(["approve", INSTALL])
        .assert()
        .success();
    check(&workspace, &[]).success();

    drop(harness);
}

#[test]
fn permissions_check_ignores_a_project_script_deferred_by_ignore_scripts() {
    let (harness, workspace) = workspace_with_unapproved_build();
    let package_json = serde_json::json!({
        "dependencies": { "@pnpm.e2e/install-script-example": "1.0.0" },
        "scripts": { "postinstall": "node -e 0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");
    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "allowBuilds:\n  '@pnpm.e2e/install-script-example': true\n",
    )
    .expect("approve the dependency build");
    pacquet(&workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    let modules = fs::read_to_string(workspace.join("node_modules/.modules.yaml"))
        .expect("read .modules.yaml");
    assert!(modules.contains(r#"".""#), "the project script must be deferred: {modules}");

    pacquet(&workspace)
        .with_args(["permissions", "check"])
        .assert()
        .success();

    drop(harness);
}

#[test]
fn permissions_check_finds_a_deferred_build_named_like_a_project_dir() {
    let (harness, workspace) = workspace_with_unapproved_build();
    let project_dir = workspace.join("@pnpm.e2e/install-script-example@1.0.0");
    fs::create_dir_all(&project_dir).expect("create the project dir");
    let project_json = serde_json::json!({
        "name": "colliding-project",
        "scripts": { "postinstall": "node -e 0" },
    });
    fs::write(project_dir.join("package.json"), project_json.to_string())
        .expect("write the project package.json");
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    fs::write(&yaml_path, format!("packages:\n  - '@pnpm.e2e/*'\n{yaml}"))
        .expect("write pnpm-workspace.yaml");
    pacquet(&workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    pacquet(&workspace)
        .with_args(["permissions", "check"])
        .assert()
        .failure();

    drop(harness);
}
