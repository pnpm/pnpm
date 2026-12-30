use super::pnpm_at;
use crate::_utils::{
    append_workspace_yaml_key,
    bravo_dep_mature_up_to_1_0_1_minimum_release_age,
    set_minimum_release_age,
};
use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};
use tempfile::TempDir;

fn declare_config_dependency(workspace: &Path, specifier: &str) {
    declare_named_config_dependency(workspace, "@pnpm.e2e/bravo-dep", specifier);
}

fn declare_named_config_dependency(workspace: &Path, name: &str, specifier: &str) {
    fs::write(workspace.join("package.json"), serde_json::json!({}).to_string())
        .expect("write package.json");
    append_workspace_yaml_key(
        workspace,
        "configDependencies",
        format!("{{'{name}': '{specifier}'}}"),
    );
}

fn installed_bravo_dep_version(workspace: &Path) -> String {
    let manifest = fs::read_to_string(workspace.join(
        "node_modules/.pnpm-config/@pnpm.e2e/bravo-dep/package.json",
    ))
    .expect("read the installed config dependency");
    let manifest: serde_json::Value = serde_json::from_str(&manifest).expect("parse package.json");
    manifest["version"]
        .as_str()
        .expect("version")
        .to_string()
}

/// Resolving a config dependency picks a version that the frozen install's
/// registry verification accepts.
#[test]
fn config_dependency_resolution_skips_versions_newer_than_minimum_release_age() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    declare_config_dependency(&workspace, "^1.0.0");
    set_minimum_release_age(&workspace, bravo_dep_mature_up_to_1_0_1_minimum_release_age());

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(installed_bravo_dep_version(&workspace), "1.0.1");

    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_eq!(installed_bravo_dep_version(&workspace), "1.0.1");

    drop((root, mock_instance));
}

#[test]
fn config_dependency_newer_than_minimum_release_age_is_rejected() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    declare_config_dependency(&workspace, "1.1.0");
    set_minimum_release_age(&workspace, bravo_dep_mature_up_to_1_0_1_minimum_release_age());

    let output = pnpm_at(&workspace)
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("minimumReleaseAge"), "stderr: {stderr}");

    drop((root, mock_instance));
}

#[test]
fn scoped_version_exclusion_admits_only_the_pinned_release() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    declare_config_dependency(&workspace, "^1.0.0");
    set_minimum_release_age(&workspace, 100 * 365 * 24 * 60);
    append_workspace_yaml_key(
        &workspace,
        "minimumReleaseAgeExclude",
        "['@pnpm.e2e/bravo-*@1.0.1']",
    );

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(installed_bravo_dep_version(&workspace), "1.0.1");
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();

    drop((root, mock_instance));
}

/// A config dependency is resolved and verified before any config
/// dependency's `updateConfig` hook runs, so only `pnpm-workspace.yaml` can
/// exempt it.
#[test]
fn minimum_release_age_exclude_in_workspace_yaml_admits_a_config_dependency() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    declare_config_dependency(&workspace, "^1.1.0");
    set_minimum_release_age(&workspace, bravo_dep_mature_up_to_1_0_1_minimum_release_age());
    append_workspace_yaml_key(&workspace, "minimumReleaseAgeExclude", "['@pnpm.e2e/bravo-dep']");

    append_workspace_yaml_key(&workspace, "minimumReleaseAgeExcludePrune", "true");
    append_workspace_yaml_key(&workspace, "trustPolicyExcludePrune", "true");
    append_workspace_yaml_key(
        &workspace,
        "trustPolicyExclude",
        "['@pnpm.e2e/bravo-dep@1.0.0 || 1.1.0', 'unused-plugin']",
    );

    pnpm_at(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let yaml =
        fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read workspace settings");
    let settings: pnpm_config::WorkspaceSettings =
        serde_saphyr::from_str(&yaml).expect("parse settings");
    assert_eq!(settings.minimum_release_age_exclude, Some(vec!["@pnpm.e2e/bravo-dep".into()]));
    assert_eq!(settings.trust_policy_exclude, Some(vec!["@pnpm.e2e/bravo-dep@1.1.0".into()]));
    fs::remove_dir_all(workspace.join("node_modules")).expect("remove node_modules");
    pnpm_at(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert_eq!(installed_bravo_dep_version(&workspace), "1.1.0");

    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml = fs::read_to_string(&yaml_path).expect("read workspace settings");
    let mut document: serde_json::Value = serde_saphyr::from_str(&yaml).expect("parse settings");
    document["configDependencies"] = serde_json::json!({});
    fs::write(&yaml_path, serde_saphyr::to_string(&document).expect("serialize settings"))
        .expect("remove the config dependency declaration");
    pnpm_at(&workspace)
        .with_args(["install", "--force"])
        .assert()
        .success();
    let yaml = fs::read_to_string(&yaml_path).expect("read workspace settings");
    let settings: pnpm_config::WorkspaceSettings =
        serde_saphyr::from_str(&yaml).expect("parse settings");
    assert_eq!(settings.minimum_release_age_exclude, None);
    assert_eq!(settings.trust_policy_exclude, Some(vec![]));
    assert_eq!(settings.minimum_release_age_exclude_prune, Some(true));
    assert_eq!(
        settings.trust_policy_exclude_prune.map(
            pnpm_workspace::map_settings::UnusedEntryPolicy::from
        ),
        Some(pnpm_workspace::map_settings::UnusedEntryPolicy::Prune),
    );

    drop((root, mock_instance));
}

#[test]
fn config_dependency_with_an_optional_dependency_newer_than_minimum_release_age_is_rejected() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    declare_named_config_dependency(&workspace, "@pnpm.e2e/optional-platform-selector", "2.0.0");
    set_minimum_release_age(&workspace, 100 * 365 * 24 * 60);
    append_workspace_yaml_key(
        &workspace,
        "minimumReleaseAgeExclude",
        "['@pnpm.e2e/optional-platform-selector']",
    );

    let output = pnpm_at(&workspace)
        .with_arg("install")
        .output()
        .expect("run pnpm install");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("minimumReleaseAge"), "stderr: {stderr}");

    drop((root, mock_instance));
}

#[test]
fn frozen_install_keeps_the_excluded_versions_that_are_old_enough() {
    let member = ("member/package.json", r#"{"name": "member"}"#);
    for files in [&[][..], &[member]] {
        let project = ProjectWithExcludedVersions::new(files);
        for (command, ci) in
            [(&["install", "--frozen-lockfile"][..], "false"), (&["install"], "true")]
        {
            project.remove_modules();
            pnpm_at(&project.workspace)
                .with_env("XDG_CONFIG_HOME", project.config_home())
                .with_env("PNPM_CONFIG_CI", ci)
                .with_args(command)
                .assert()
                .success();
            assert_eq!(project.excludes(), ["@pnpm.e2e/bravo-dep@1.0.0 || 1.0.1 || 1.1.0"]);
        }
        project.remove_modules();
        project.assert_prunes(&["install", "--no-frozen-lockfile"]);
    }
}

#[test]
fn pruning_old_enough_versions_keeps_a_project_with_a_pnpmfile_up_to_date() {
    let project = ProjectWithExcludedVersions::new(&[(".pnpmfile.cjs", "module.exports = {}\n")]);
    project.remove_modules();
    project.assert_prunes(&["install"]);
}

#[test]
fn commands_that_change_dependencies_prune_the_old_enough_versions() {
    for command in [
        &["add", "@pnpm.e2e/bravo-dep@1.1.0"][..],
        &["remove", "unused"],
        &["update"],
        &["dedupe"],
        &["add", "--lockfile-only", "@pnpm.e2e/bravo-dep@1.1.0"],
    ] {
        ProjectWithExcludedVersions::new(&[]).assert_prunes(command);
    }
}

#[test]
fn commands_prune_the_old_enough_versions_with_dedicated_lockfiles() {
    for command in
        [&["--recursive", "remove", "unused"][..], &["--recursive", "update"], &["dedupe"]]
    {
        let project = ProjectWithExcludedVersions::new(&[(
            "member/package.json",
            r#"{"name": "member", "dependencies": {"unused": "npm:@pnpm.e2e/bravo-dep@1.0.1"}}"#,
        )]);
        project.assert_prunes(command);
    }
}

#[test]
fn pruning_the_last_exclusion_brings_back_the_global_list() {
    for global_excludes in ["@pnpm.e2e/bravo-dep@1.0.0 || 1.0.1", "@pnpm.e2e/foo@100.0.0"] {
        for pnpmfile in [&[][..], &[(".pnpmfile.cjs", "module.exports = {}\n")]] {
            let project = ProjectWithExcludedVersions::new(pnpmfile);
            fs::write(
                project.config_home().join("pnpm/config.yaml"),
                format!("minimumReleaseAgeExclude: ['{global_excludes}']\n"),
            )
            .expect("write the global config");
            let yaml_path = project.workspace.join("pnpm-workspace.yaml");
            let yaml = fs::read_to_string(&yaml_path).expect("read workspace settings");
            // Without a pnpmfile, 1.1.0 stays to be pruned because nothing resolves it.
            if !pnpmfile.is_empty() {
                fs::write(&yaml_path, yaml.replace(" || 1.1.0", ""))
                    .expect("narrow the exclusions");
            }
            fs::write(
                project.workspace.join("package.json"),
                r#"{"dependencies": {"old": "npm:@pnpm.e2e/bravo-dep@1.0.1"}}"#,
            )
            .expect("remove the version that is too new");

            project.run(&["install", "--no-frozen-lockfile"]);
            assert!(project.excludes().is_empty());
            project.run(&["exec", "node", "--version"]);
        }
    }
}

/// An installed project that excludes `@pnpm.e2e/bravo-dep` 1.0.0, 1.0.1, and
/// 1.1.0. All of them stay in the lockfile, and only 1.1.0 is too new.
/// The project becomes a workspace with dedicated lockfiles if `files`
/// contain a member.
struct ProjectWithExcludedVersions {
    workspace: PathBuf,
    root: TempDir,
    _registry: AddMockedRegistry,
}

impl ProjectWithExcludedVersions {
    fn new(files: &[(&str, &str)]) -> Self {
        let CommandTempCwd { root, workspace, npmrc_info, .. } =
            CommandTempCwd::init().add_mocked_registry();
        declare_config_dependency(&workspace, "1.0.0");
        let manifest = serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/bravo-dep": "1.1.0",
                "old": "npm:@pnpm.e2e/bravo-dep@1.0.1",
                "unused": "npm:@pnpm.e2e/bravo-dep@1.0.1",
            },
        });
        fs::write(workspace.join("package.json"), manifest.to_string())
            .expect("write package.json");
        for (path, content) in files {
            let path = workspace.join(path);
            fs::create_dir_all(path.parent().expect("parent dir")).expect("create parent dir");
            fs::write(path, content).expect("write project file");
        }
        if workspace.join("member").exists() {
            append_workspace_yaml_key(&workspace, "packages", "[member]");
            append_workspace_yaml_key(&workspace, "sharedWorkspaceLockfile", "false");
        }
        set_minimum_release_age(&workspace, bravo_dep_mature_up_to_1_0_1_minimum_release_age());
        append_workspace_yaml_key(
            &workspace,
            "minimumReleaseAgeExclude",
            "['@pnpm.e2e/bravo-dep@1.0.0 || 1.0.1 || 1.1.0']",
        );
        let project = Self { workspace, root, _registry: npmrc_info };
        fs::create_dir_all(project.config_home().join("pnpm")).expect("create the config dir");
        project.run(&["install"]);
        assert_eq!(project.excludes(), ["@pnpm.e2e/bravo-dep@1.0.0 || 1.0.1 || 1.1.0"]);
        append_workspace_yaml_key(&project.workspace, "minimumReleaseAgeExcludePrune", "true");
        append_workspace_yaml_key(&project.workspace, "verifyDepsBeforeRun", "error");
        project
    }

    fn assert_prunes(&self, command: &[&str]) {
        eprintln!("pnpm {}", command.join(" "));
        self.run(command);
        assert_eq!(self.excludes(), ["@pnpm.e2e/bravo-dep@1.1.0"]);
        self.run(&["exec", "node", "--version"]);
    }

    fn remove_modules(&self) {
        fs::remove_dir_all(self.workspace.join("node_modules")).expect("remove node_modules");
    }

    fn config_home(&self) -> PathBuf {
        self.root.path().join("xdg-config")
    }

    fn run(&self, args: &[&str]) {
        pnpm_at(&self.workspace)
            .with_env("XDG_CONFIG_HOME", self.config_home())
            .with_args(args)
            .assert()
            .success();
    }

    fn excludes(&self) -> Vec<String> {
        let yaml = fs::read_to_string(self.workspace.join("pnpm-workspace.yaml"))
            .expect("read workspace settings");
        let settings: pnpm_config::WorkspaceSettings =
            serde_saphyr::from_str(&yaml).expect("parse settings");
        settings.minimum_release_age_exclude.unwrap_or_default()
    }
}
