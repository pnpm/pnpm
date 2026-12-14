//! An npm package that `dependenciesMeta.<name>.tool` marks: only its
//! commands are linked into the project, and the tool lives with its
//! dependencies in the global virtual store.

use crate::_utils::read_lockfile;
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    registry::TestRegistry,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
    process::Command,
};

const TOOL: &str = "@pnpm.e2e/hello-world-js-bin-parent";
const TOOL_DEPENDENCY: &str = "@pnpm.e2e/hello-world-js-bin";

struct Project {
    root: tempfile::TempDir,
    workspace: PathBuf,
    store_dir: PathBuf,
    _mock: TestRegistry,
}

impl Project {
    fn new(manifest: &serde_json::Value) -> Self {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { store_dir, mock_instance, .. } = npmrc_info;
        fs::write(workspace.join("package.json"), manifest.to_string()).unwrap();
        Project { root, workspace, store_dir, _mock: mock_instance }
    }

    fn pnpm(&self, args: &[&str]) -> String {
        let output = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&self.workspace)
            .with_args(args)
            .assert()
            .success();
        let output = output.get_output();
        [&output.stdout, &output.stderr]
            .map(|stream| String::from_utf8_lossy(stream).into_owned())
            .join("\n")
    }

    fn pnpm_fails(&self, args: &[&str]) -> String {
        let output = Command::cargo_bin("pnpm")
            .expect("find the pnpm binary")
            .with_current_dir(&self.workspace)
            .with_args(args)
            .assert()
            .failure();
        let output = output.get_output();
        [&output.stdout, &output.stderr]
            .map(|stream| String::from_utf8_lossy(stream).into_owned())
            .join("\n")
    }

    /// Whether a frozen install has to materialize the tree.
    fn frozen_install_materializes(&self) -> bool {
        self.pnpm(&["install", "--frozen-lockfile", "--offline", "--reporter=ndjson"])
            .contains(r#""name":"pnpm:stats""#)
    }

    fn write_manifest(&self, manifest: &serde_json::Value) {
        fs::write(self.workspace.join("package.json"), manifest.to_string()).unwrap();
    }

    fn append_settings(&self, settings: &str) {
        let path = self.workspace.join("pnpm-workspace.yaml");
        let mut yaml = fs::read_to_string(&path).unwrap();
        yaml.push_str(settings);
        fs::write(&path, yaml).unwrap();
    }

    fn manifest(&self) -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(self.workspace.join("package.json")).unwrap())
            .unwrap()
    }

    fn tool_link(&self) -> PathBuf {
        self.modules()
            .join(".pnpm-tools")
            .join(TOOL)
    }

    fn modules(&self) -> PathBuf {
        self.workspace.join("node_modules")
    }

    fn global_virtual_store(&self) -> PathBuf {
        self.store_dir
            .join(pnpm_store_dir::STORE_VERSION)
            .join("links")
            .canonicalize()
            .unwrap()
    }
}

fn tool_manifest() -> serde_json::Value {
    serde_json::json!({
        "devDependencies": { TOOL: "1.0.0" },
        "dependenciesMeta": { TOOL: { "tool": true } },
    })
}

/// Whether anything, a link or a directory, is at `path`.
fn has_entry(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.file_type().is_symlink() || metadata.is_dir())
}

#[test]
fn a_tool_links_only_its_commands() {
    let project = Project::new(&tool_manifest());

    project.pnpm(&["install"]);

    let modules = project.modules();
    assert!(!has_entry(&modules.join(TOOL)), "the tool is importable");
    assert!(!has_entry(&modules.join(TOOL_DEPENDENCY)), "the tool's dependency is hoisted");
    assert!(!has_entry(&modules.join(".pnpm/node_modules").join(TOOL_DEPENDENCY)));
    let command = if cfg!(windows) { "hello-world-js-bin.cmd" } else { "hello-world-js-bin" };
    assert!(
        modules
            .join(".bin")
            .join(command)
            .exists(),
        "the tool's command is not linked",
    );
    let output = project.pnpm(&["exec", "hello-world-js-bin"]);
    assert!(output.contains("Hello world from hello-world-js-bin-parent!"), "{output}");
    let tool = project
        .tool_link()
        .canonicalize()
        .unwrap();
    assert!(tool.starts_with(project.global_virtual_store()), "{}", tool.display());
    let dependency = tool
        .parent()
        .unwrap()
        .join("hello-world-js-bin")
        .canonicalize()
        .unwrap();
    assert!(dependency.starts_with(project.global_virtual_store()), "{}", dependency.display());
    let lockfile = read_lockfile(&project.workspace.join("pnpm-lock.yaml"));
    assert_eq!(
        lockfile.importers["."].dependencies_meta,
        Some(serde_json::json!({ TOOL: { "tool": true } })),
    );
    drop(project.root);
}

#[test]
fn a_repeat_install_is_up_to_date_until_the_tool_is_gone() {
    let project = Project::new(&tool_manifest());
    project.pnpm(&["install"]);

    assert!(!project.frozen_install_materializes(), "an intact tree was materialized again");

    let tool = project
        .tool_link()
        .canonicalize()
        .unwrap();
    fs::remove_file(tool.join("package.json")).unwrap();
    assert!(project.frozen_install_materializes(), "a broken tool was not restored");
    assert!(tool.join("package.json").is_file());

    let dependency = tool
        .parent()
        .unwrap()
        .join("hello-world-js-bin")
        .canonicalize()
        .unwrap();
    fs::remove_file(dependency.join("package.json")).unwrap();
    assert!(
        project.frozen_install_materializes(),
        "a broken dependency of a tool was not restored",
    );
    assert!(dependency.join("package.json").is_file());
}

#[test]
fn a_dependency_becomes_a_tool_and_back() {
    let project = Project::new(&serde_json::json!({ "devDependencies": { TOOL: "1.0.0" } }));
    project.pnpm(&["install"]);
    assert!(has_entry(&project.modules().join(TOOL)));

    project.write_manifest(&tool_manifest());
    project.pnpm(&["install"]);
    assert!(!has_entry(&project.modules().join(TOOL)), "the old link is left");
    assert!(has_entry(&project.tool_link()));

    project.write_manifest(&serde_json::json!({ "devDependencies": { TOOL: "1.0.0" } }));
    project.pnpm(&["install"]);
    assert!(has_entry(&project.modules().join(TOOL)));
    assert!(!has_entry(&project.tool_link()), "the tool link is left");
    assert!(
        !project
            .modules()
            .join(".pnpm-tools")
            .exists(),
        "the tools directory is left",
    );
}

#[test]
fn store_prune_keeps_a_tool() {
    let project = Project::new(&tool_manifest());
    project.pnpm(&["install"]);

    project.pnpm(&["store", "prune"]);

    assert!(
        project
            .tool_link()
            .join("package.json")
            .is_file(),
        "the tool was pruned",
    );
    assert!(!project.frozen_install_materializes());
}

#[test]
fn list_reports_the_tool() {
    let project = Project::new(&tool_manifest());
    project.pnpm(&["install"]);

    let listed = project.pnpm(&["list", "--depth=1", "--parseable"]);

    let tool = dunce::canonicalize(project.tool_link()).unwrap();
    let is_listed = listed
        .lines()
        .map(dunce::canonicalize)
        .any(|listed_dir| listed_dir.is_ok_and(|listed_dir| listed_dir == tool));
    assert!(is_listed, "{} is not listed in:\n{listed}", tool.display());
    let dependency = dunce::canonicalize(
        tool.parent()
            .unwrap()
            .join("hello-world-js-bin"),
    )
    .unwrap();
    let is_listed = listed
        .lines()
        .map(dunce::canonicalize)
        .any(|listed_dir| listed_dir.is_ok_and(|listed_dir| listed_dir == dependency));
    assert!(is_listed, "{} is not listed in:\n{listed}", dependency.display());
}

#[test]
fn the_hoisted_linker_installs_a_tool_as_a_dependency() {
    let project = Project::new(&tool_manifest());
    project.append_settings("nodeLinker: hoisted\n");

    project.pnpm(&["install"]);

    assert!(
        project
            .modules()
            .join(TOOL)
            .join("package.json")
            .is_file(),
    );
    let command = if cfg!(windows) { "hello-world-js-bin.cmd" } else { "hello-world-js-bin" };
    assert!(
        project
            .modules()
            .join(".bin")
            .join(command)
            .exists(),
    );
    assert!(!project.frozen_install_materializes(), "an intact tree was materialized again");
}

#[test]
fn a_tool_that_takes_peers_from_the_project_fails_the_install() {
    let tool = "@pnpm.e2e/abc-parent-with-missing-peers";
    let project = Project::new(&serde_json::json!({
        "devDependencies": {
            tool: "1.0.0",
            "@pnpm.e2e/peer-a": "1.0.0",
            "@pnpm.e2e/peer-b": "1.0.0",
            "@pnpm.e2e/peer-c": "1.0.0",
        },
        "dependenciesMeta": { tool: { "tool": true } },
    }));

    let output = project.pnpm_fails(&["install"]);

    assert!(output.contains("ERR_PNPM_TOOL_NEEDS_PEERS"), "{output}");
    assert!(!project.workspace.join("pnpm-lock.yaml").exists(), "{output}");
}

/// The peers `autoInstallPeers` installs for a tool are no dependencies of
/// the project.
#[test]
fn a_tool_whose_peers_are_installed_for_it_installs() {
    let tool = "@pnpm.e2e/abc-parent-with-missing-peers";
    let project = Project::new(&serde_json::json!({
        "devDependencies": { tool: "1.0.0" },
        "dependenciesMeta": { tool: { "tool": true } },
    }));

    project.pnpm(&["install"]);

    assert!(has_entry(
        &project
            .modules()
            .join(".pnpm-tools")
            .join(tool)
    ));
}

#[test]
fn a_tool_in_dependencies_fails_the_install() {
    let project = Project::new(&serde_json::json!({
        "dependencies": { TOOL: "1.0.0" },
        "dependenciesMeta": { TOOL: { "tool": true } },
    }));

    let output = project.pnpm_fails(&["install"]);

    assert!(output.contains("ERR_PNPM_TOOL_OUTSIDE_DEV_DEPENDENCIES"), "{output}");
}

#[test]
fn add_save_tool_saves_an_npm_package_as_a_tool() {
    let project = Project::new(&serde_json::json!({}));

    project.pnpm(&["add", "--save-tool", &format!("{TOOL}@1.0.0")]);

    let manifest = project.manifest();
    assert_eq!(manifest["devDependencies"][TOOL], "1.0.0", "{manifest}");
    assert_eq!(manifest["dependenciesMeta"][TOOL], serde_json::json!({ "tool": true }));
    assert!(has_entry(&project.tool_link()));
    assert!(!has_entry(&project.modules().join(TOOL)));
}

#[test]
fn add_keeps_an_npm_package_a_tool() {
    let project = Project::new(&tool_manifest());

    project.pnpm(&["add", &format!("{TOOL}@1.0.0")]);

    let manifest = project.manifest();
    assert_eq!(manifest["devDependencies"][TOOL], "1.0.0", "{manifest}");
    assert_eq!(manifest["dependenciesMeta"][TOOL], serde_json::json!({ "tool": true }));
    assert!(has_entry(&project.tool_link()));
}

#[test]
fn add_to_dependencies_turns_a_tool_into_a_dependency() {
    let project = Project::new(&tool_manifest());

    project.pnpm(&["add", "--save-prod", &format!("{TOOL}@1.0.0")]);

    let manifest = project.manifest();
    assert_eq!(manifest["dependencies"][TOOL], "1.0.0", "{manifest}");
    assert!(manifest.get("dependenciesMeta").is_none(), "{manifest}");
    assert!(has_entry(&project.modules().join(TOOL)));
}

#[test]
fn a_frozen_store_keeps_the_tool_in_the_project() {
    let project = Project::new(&tool_manifest());
    project.pnpm(&["install"]);
    fs::remove_dir_all(project.modules()).unwrap();

    project.pnpm(&["install", "--frozen-lockfile", "--offline", "--frozen-store"]);

    let tool = project
        .tool_link()
        .canonicalize()
        .unwrap();
    let local_store = project
        .modules()
        .join(".pnpm")
        .canonicalize()
        .unwrap();
    assert!(tool.starts_with(local_store), "{}", tool.display());
    assert!(!has_entry(&project.modules().join(TOOL)));
}

#[test]
fn a_tool_that_builds_is_built_in_the_global_virtual_store() {
    let tool = "@pnpm.e2e/pre-and-postinstall-scripts-example";
    let project = Project::new(&serde_json::json!({
        "devDependencies": { tool: "1.0.0" },
        "dependenciesMeta": { tool: { "tool": true } },
    }));
    project.append_settings(&format!("allowBuilds:\n  '{tool}': true\n"));

    project.pnpm(&["install"]);

    let slot = project
        .modules()
        .join(".pnpm-tools")
        .join(tool)
        .canonicalize()
        .unwrap();
    assert!(slot.starts_with(project.global_virtual_store()), "{}", slot.display());
    assert!(slot.join("generated-by-postinstall.js").is_file(), "the tool was not built");
    assert!(!project.frozen_install_materializes(), "an intact tree was materialized again");
}

#[test]
fn a_tool_that_another_dependency_takes_as_a_peer_fails_the_install() {
    let project = Project::new(&serde_json::json!({
        "devDependencies": {
            "@pnpm.e2e/abc": "1.0.0",
            "@pnpm.e2e/peer-a": "1.0.0",
            "@pnpm.e2e/peer-b": "1.0.0",
            "@pnpm.e2e/peer-c": "1.0.0",
        },
        "dependenciesMeta": { "@pnpm.e2e/peer-a": { "tool": true } },
    }));

    let output = project.pnpm_fails(&["install"]);

    assert!(output.contains("ERR_PNPM_TOOL_IS_PEER"), "{output}");
    assert!(output.contains("@pnpm.e2e/abc@1.0.0"), "{output}");
}

#[test]
fn a_redirected_tools_dir_is_replaced() {
    let project = Project::new(&tool_manifest());
    let outside = project.root.path().join("outside");
    fs::create_dir_all(project.modules()).unwrap();
    fs::create_dir_all(&outside).unwrap();
    pnpm_fs::symlink_dir(&outside, &project.modules().join(".pnpm-tools")).unwrap();

    project.pnpm(&["install"]);

    assert!(
        fs::read_dir(&outside)
            .unwrap()
            .next()
            .is_none(),
        "a tool was linked outside",
    );
    assert!(has_entry(&project.tool_link()));
}

#[test]
fn symlink_false_keeps_the_tool_in_the_project() {
    let project = Project::new(&tool_manifest());
    project.append_settings("symlink: false\n");

    project.pnpm(&["install"]);

    assert!(
        !project.store_dir
            .join(pnpm_store_dir::STORE_VERSION)
            .join("links")
            .exists(),
    );
    let command = if cfg!(windows) { "hello-world-js-bin.cmd" } else { "hello-world-js-bin" };
    assert!(
        project
            .modules()
            .join(".bin")
            .join(command)
            .exists(),
    );
}

/// A regular dependency that shares a dependency with a tool links it where
/// the install placed it, also after `frozenStore` moved it back into the
/// project.
#[test]
fn a_frozen_store_relinks_a_dependency_shared_with_a_tool() {
    let regular = "@pnpm.e2e/pre-and-postinstall-scripts-example";
    let project = Project::new(&serde_json::json!({
        "devDependencies": { TOOL: "1.0.0", regular: "1.0.0" },
        "dependenciesMeta": { TOOL: { "tool": true } },
    }));
    project.pnpm(&["install", "--ignore-scripts"]);
    let shared_link = project
        .modules()
        .join(regular)
        .canonicalize()
        .unwrap()
        .parent()
        .unwrap()
        .join("hello-world-js-bin");
    let shared = shared_link.canonicalize().unwrap();
    assert!(shared.starts_with(project.global_virtual_store()), "{}", shared.display());

    project.pnpm(&[
        "install",
        "--frozen-lockfile",
        "--offline",
        "--frozen-store",
        "--ignore-scripts",
    ]);

    let shared = shared_link.canonicalize().unwrap();
    let local_store = project
        .modules()
        .join(".pnpm")
        .canonicalize()
        .unwrap();
    assert!(shared.starts_with(local_store), "{}", shared.display());
}

#[test]
fn a_tool_whose_own_dependency_provides_its_peer_installs() {
    for tool in ["@pnpm.e2e/has-default-peer", "@pnpm.e2e/has-optional-peer-also-in-deps"] {
        let project = Project::new(&serde_json::json!({
            "devDependencies": { tool: "1.0.0" },
            "dependenciesMeta": { tool: { "tool": true } },
        }));

        project.pnpm(&["install"]);

        let lockfile = fs::read_to_string(project.workspace.join("pnpm-lock.yaml")).unwrap();
        assert!(
            has_entry(
                &project
                    .modules()
                    .join(".pnpm-tools")
                    .join(tool)
            ),
            "{lockfile}",
        );
    }
}

#[test]
fn list_reports_a_dependency_shared_with_a_tool() {
    let project = Project::new(&serde_json::json!({
        "devDependencies": { TOOL: "1.0.0", TOOL_DEPENDENCY: "1.0.0" },
        "dependenciesMeta": { TOOL: { "tool": true } },
    }));
    project.pnpm(&["install"]);

    let listed = project.pnpm(&["list", "--parseable"]);

    let shared = project
        .modules()
        .join(TOOL_DEPENDENCY)
        .canonicalize()
        .unwrap();
    assert!(shared.starts_with(project.global_virtual_store()), "{}", shared.display());
    let shared = dunce::canonicalize(&shared).unwrap();
    let is_listed = listed
        .lines()
        .map(dunce::canonicalize)
        .any(|listed_dir| listed_dir.is_ok_and(|listed_dir| listed_dir == shared));
    assert!(is_listed, "{} is not listed in:\n{listed}", shared.display());
}

/// An earlier pnpm linked a tool at its alias. The install that links it
/// under the tools directory removes that link.
#[test]
fn an_install_removes_the_alias_link_of_a_tool() {
    let project = Project::new(&tool_manifest());
    project.pnpm(&["install"]);
    // The slot's package directory, as a link names it: it can itself link
    // elsewhere, such as into a clone cache on macOS.
    let tool_link = project.tool_link();
    let slot = tool_link
        .parent()
        .unwrap()
        .join(fs::read_link(&tool_link).unwrap());
    fs::create_dir_all(project.modules().join("@pnpm.e2e")).unwrap();
    pnpm_fs::symlink_dir(&slot, &project.modules().join(TOOL)).unwrap();
    fs::remove_dir_all(project.modules().join(".pnpm-tools")).unwrap();
    // The workspace state an earlier pnpm wrote does not vouch for the tree.
    fs::remove_file(project.modules().join(".pnpm-workspace-state-v1.json")).unwrap();

    project.pnpm(&["install"]);

    assert!(!has_entry(&project.modules().join(TOOL)), "the alias link is left");
    assert!(has_entry(&project.tool_link()));
}

/// Under `dedupeDirectDeps`, the root's regular dependency does not stand in
/// for a project's tool of the same version, so a repeat install neither
/// removes nor relinks the tool.
#[test]
fn dedupe_direct_deps_keeps_a_tool_the_root_lists_as_a_dependency() {
    let project = Project::new(&serde_json::json!({ "devDependencies": { TOOL: "1.0.0" } }));
    project.append_settings("packages:\n  - app\ndedupeDirectDeps: true\n");
    let app = project.workspace.join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("package.json"), tool_manifest().to_string()).unwrap();
    project.pnpm(&["install"]);
    let tool = app.join("node_modules/.pnpm-tools").join(TOOL);
    assert!(has_entry(&tool));
    fs::remove_file(project.modules().join(".pnpm-workspace-state-v1.json")).unwrap();

    let output = project.pnpm(&["install", "--reporter=ndjson"]);

    assert!(has_entry(&tool));
    assert!(!output.contains(r#""removed":{"#), "{output}");
}

#[test]
fn an_install_keeps_a_link_of_the_user_at_the_alias_of_a_tool() {
    // A directory of the user's own, and the tool's package in another
    // project's `node_modules`, which ends like a slot's.
    for own in ["own", "other/node_modules/@pnpm.e2e/hello-world-js-bin-parent"] {
        let project = Project::new(&tool_manifest());
        project.pnpm(&["install"]);
        let own = project.root.path().join(own);
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("package.json"), r#"{"name":"own","version":"1.0.0"}"#).unwrap();
        fs::create_dir_all(project.modules().join("@pnpm.e2e")).unwrap();
        pnpm_fs::symlink_dir(&own, &project.modules().join(TOOL)).unwrap();
        fs::remove_dir_all(project.modules().join(".pnpm-tools")).unwrap();
        fs::remove_file(project.modules().join(".pnpm-workspace-state-v1.json")).unwrap();

        project.pnpm(&["install"]);

        assert!(has_entry(&project.modules().join(TOOL)), "the link to {} is gone", own.display());
        assert!(has_entry(&project.tool_link()));
    }
}
