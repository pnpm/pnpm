//! `sideEffectsCache.key`: the environment variables a project's dependency
//! builds depend on, and whether the Node.js major is part of their key.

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
    process::{
        Command,
        Output,
    },
};

/// Writes the environment of its `install` script to `env.json`.
const ENV_WRITER: &str = "@pnpm.e2e/write-lifecycle-env";

#[test]
fn projects_that_differ_in_a_listed_variable_build_their_own() {
    let projects = Projects::new(&Layout::listing("BUILD_FLAVOR"));
    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    projects.install_second(&[("BUILD_FLAVOR", "second")]);
    assert_eq!(projects.build_flavors(), ["first", "second"]);
}

#[test]
fn projects_that_differ_in_a_listed_variable_build_their_own_under_the_global_virtual_store() {
    let layout = Layout { global_virtual_store: true, ..Layout::listing("BUILD_FLAVOR") };
    let projects = Projects::new(&layout);
    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    projects.install_second(&[("BUILD_FLAVOR", "second")]);
    assert_eq!(projects.build_flavors(), ["first", "second"]);
}

/// The listed variable is equal, so the second project restores the first
/// project's build although it would have built another flavor.
#[test]
fn projects_with_equal_listed_values_share_the_build() {
    let projects = Projects::new(&Layout::listing("BUILD_TARGET"));
    projects.install_first(&[("BUILD_TARGET", "electron"), ("BUILD_FLAVOR", "first")]);
    projects.install_second(&[("BUILD_TARGET", "electron"), ("BUILD_FLAVOR", "second")]);
    assert_eq!(projects.build_flavors(), ["first", "first"]);
}

#[test]
fn a_variable_an_update_config_hook_sets_takes_part_in_the_key() {
    let layout = Layout { pnpmfile: true, ..Layout::listing("BUILD_TARGET") };
    let projects = Projects::new(&layout);
    projects.install_first(&[("HOOK_TARGET", "electron"), ("BUILD_FLAVOR", "first")]);
    projects.install_second(&[("HOOK_TARGET", "node"), ("BUILD_FLAVOR", "second")]);
    assert_eq!(projects.build_flavors(), ["first", "second"]);
}

/// `store status` computes the slots `install` computed, which depend on the
/// value the hook sets.
#[test]
fn store_status_sees_a_value_an_update_config_hook_sets() {
    let layout =
        Layout { global_virtual_store: true, pnpmfile: true, ..Layout::listing("BUILD_TARGET") };
    let projects = Projects::new(&layout);
    let env = [("HOOK_TARGET", "electron"), ("BUILD_FLAVOR", "first")];
    projects.install_first(&env);
    assert_success(&run_pnpm(&projects.first, &env, &["store", "status"]));
}

#[test]
fn a_changed_listed_variable_replaces_the_linked_build() {
    let projects = Projects::new(&Layout::listing("BUILD_FLAVOR"));
    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    projects.install_first(&[("BUILD_FLAVOR", "second")]);
    assert_eq!(build_flavor(&projects.first), "second");
    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    assert_eq!(build_flavor(&projects.first), "first");
}

#[test]
fn a_changed_listed_variable_replaces_the_linked_build_under_the_global_virtual_store() {
    let layout = Layout { global_virtual_store: true, ..Layout::listing("BUILD_FLAVOR") };
    let projects = Projects::new(&layout);
    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    projects.install_first(&[("BUILD_FLAVOR", "second")]);
    assert_eq!(build_flavor(&projects.first), "second");
}

#[test]
fn a_changed_listed_variable_replaces_the_linked_build_under_the_hoisted_linker() {
    let layout = Layout { hoisted: true, ..Layout::listing("BUILD_FLAVOR") };
    let projects = Projects::new(&layout);
    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    // Output only the first build wrote, which the second must not inherit.
    let leftover = package_dir(&projects.first).join("first-target-output");
    fs::write(&leftover, "").expect("write the first build's output");
    projects.install_first(&[("BUILD_FLAVOR", "second")]);
    assert_eq!(build_flavor(&projects.first), "second");
    assert!(!leftover.exists(), "the package was built over the first target's output");
    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    assert_eq!(build_flavor(&projects.first), "first");
}

/// A filtered install after a change rebuilds only what the selected project
/// installs, so the next install of every project still sees the change.
#[test]
fn a_filtered_install_leaves_the_change_to_the_next_full_install() {
    let projects = Projects::new(&Layout::listing("BUILD_FLAVOR"));
    let workspace = &projects.first;
    make_workspace(workspace, &[("a", false), ("b", true)]);
    let project_b = workspace.join("packages").join("b");

    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    assert_eq!(build_flavor(&project_b), "first");
    install_filtered(workspace, "a", "second");
    projects.install_first(&[("BUILD_FLAVOR", "second")]);
    assert_eq!(build_flavor(&project_b), "second");
}

/// A filtered install that rebuilds a package under another key leaves a
/// tree of two keys behind, so a full install back under the first key
/// replaces that build too.
#[test]
fn a_filtered_install_under_another_key_is_undone_by_the_next_full_install() {
    let projects = Projects::new(&Layout::listing("BUILD_FLAVOR"));
    let workspace = &projects.first;
    make_workspace(workspace, &[("a", true), ("b", true)]);
    let project_a = workspace.join("packages").join("a");

    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    install_filtered(workspace, "a", "second");
    assert_eq!(build_flavor(&project_a), "second");
    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    assert_eq!(build_flavor(&project_a), "first");
}

/// An install that runs no builds keeps the linked build, and leaves the
/// change to the next install that runs them.
#[test]
fn an_install_without_scripts_keeps_the_build_until_one_with_scripts() {
    let layout = Layout { hoisted: true, ..Layout::listing("BUILD_FLAVOR") };
    let projects = Projects::new(&layout);
    projects.install_first(&[("BUILD_FLAVOR", "first")]);
    assert_success(&run_pnpm(
        &projects.first,
        &[("BUILD_FLAVOR", "second")],
        &["install", "--ignore-scripts"],
    ));
    assert_eq!(build_flavor(&projects.first), "first");
    projects.install_first(&[("BUILD_FLAVOR", "second")]);
    assert_eq!(build_flavor(&projects.first), "second");
}

/// Turn `workspace` into a workspace of `projects`, each named and depending
/// on [`ENV_WRITER`] when its flag is set.
fn make_workspace(workspace: &Path, projects: &[(&str, bool)]) {
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
    yaml.push_str("packages:\n  - packages/*\n");
    fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");
    fs::write(workspace.join("package.json"), r#"{"name":"root","private":true}"#)
        .expect("write the root manifest");
    for (name, builds) in projects {
        let dependencies = if *builds {
            serde_json::json!({ ENV_WRITER: "1.0.0" })
        } else {
            serde_json::json!({})
        };
        let dir = workspace.join("packages").join(name);
        fs::create_dir_all(&dir).expect("create the project");
        fs::write(
            dir.join("package.json"),
            serde_json::json!({ "name": name, "version": "1.0.0", "dependencies": dependencies })
                .to_string(),
        )
        .expect("write the project manifest");
    }
}

fn install_filtered(workspace: &Path, project: &str, flavor: &str) {
    assert_success(&run_pnpm(
        workspace,
        &[("BUILD_FLAVOR", flavor)],
        &["install", "--filter", project],
    ));
}

#[test]
fn a_variable_pnpm_sets_for_a_script_is_rejected() {
    let projects = Projects::new(&Layout::listing("NODE"));
    let output = install(&projects.first, &[]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        format!("{stdout}{stderr}").contains("ERR_PNPM_SIDE_EFFECTS_CACHE_KEY_RESERVED_ENV"),
        "{stdout}{stderr}",
    );
}

struct Layout {
    listed: &'static str,
    global_virtual_store: bool,
    hoisted: bool,
    /// An `updateConfig` hook that copies `HOOK_TARGET` into the
    /// `extraEnv` variable `BUILD_TARGET`.
    pnpmfile: bool,
}

impl Layout {
    fn listing(listed: &'static str) -> Self {
        Layout { listed, global_virtual_store: false, hoisted: false, pnpmfile: false }
    }
}

/// Two projects that install [`ENV_WRITER`] from one store.
struct Projects {
    first: PathBuf,
    second: PathBuf,
    _root: tempfile::TempDir,
    _registry: pnpm_testing_utils_registry::registry::TestRegistry,
}

impl Projects {
    fn new(layout: &Layout) -> Self {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;
        configure(&workspace, layout);
        let second = root.path().join("second");
        fs::create_dir(&second).expect("create the second project");
        for file in [".npmrc", "pnpm-workspace.yaml", "package.json", ".pnpmfile.mjs"] {
            if workspace.join(file).exists() {
                fs::copy(workspace.join(file), second.join(file)).expect("copy the project files");
            }
        }
        Projects { first: workspace, second, _root: root, _registry: mock_instance }
    }

    fn install_first(&self, env: &[(&str, &str)]) {
        assert_success(&install(&self.first, env));
    }

    fn install_second(&self, env: &[(&str, &str)]) {
        assert_success(&install(&self.second, env));
    }

    /// The flavor each project's linked build records, the first project's
    /// read last so that a build into a slot both share would show.
    fn build_flavors(&self) -> [String; 2] {
        [build_flavor(&self.first), build_flavor(&self.second)]
    }
}

fn install(project: &Path, env: &[(&str, &str)]) -> Output {
    run_pnpm(project, env, &["install"])
}

fn run_pnpm(project: &Path, env: &[(&str, &str)], args: &[&str]) -> Output {
    Command::cargo_bin("pnpm")
        .expect("find the pnpm binary")
        .without_ambient_pnpm_config()
        .with_current_dir(project)
        .with_envs(env)
        .with_args(args)
        .output()
        .expect("run pnpm")
}

fn configure(workspace: &Path, layout: &Layout) {
    let mut settings = format!(
        "allowBuilds:\n  '{ENV_WRITER}': true\nsideEffectsCache:\n  key:\n    env:\n      - {}\n",
        layout.listed,
    );
    if layout.hoisted {
        settings.push_str("nodeLinker: hoisted\n");
    }
    if layout.global_virtual_store {
        crate::_utils::enable_gvs_in_workspace_yaml(workspace, &settings);
    } else {
        let yaml_path = workspace.join("pnpm-workspace.yaml");
        let mut yaml = fs::read_to_string(&yaml_path).expect("read pnpm-workspace.yaml");
        yaml.push_str(&settings);
        fs::write(&yaml_path, yaml).expect("write pnpm-workspace.yaml");
    }
    if layout.pnpmfile {
        fs::write(
            workspace.join(".pnpmfile.mjs"),
            "export const hooks = {\n  updateConfig: (config) => ({\n    ...config,\n    extraEnv: { ...config.extraEnv, BUILD_TARGET: process.env.HOOK_TARGET },\n  }),\n}\n",
        )
        .expect("write .pnpmfile.mjs");
    }
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { ENV_WRITER: "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "pnpm failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

fn package_dir(project: &Path) -> PathBuf {
    project.join("node_modules").join(ENV_WRITER)
}

fn build_flavor(project: &Path) -> String {
    let env_json = package_dir(project).join("env.json");
    let env: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&env_json).expect("read env.json"))
            .expect("parse env.json");
    env["BUILD_FLAVOR"]
        .as_str()
        .expect("the build recorded BUILD_FLAVOR")
        .to_string()
}
