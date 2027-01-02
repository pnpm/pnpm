//! Agent skills shipped by direct dependencies: recorded as awaiting
//! approval on install, linked into the agent skill directories once
//! `permissions` approves them, and pruned once it no longer does.

mod local_deps;

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    command_env::CommandTestExt,
    git_repo::GitRepoFixture,
};
use std::{
    fs,
    path::Path,
    process::Command,
};

const PACKAGE: &str = "@pnpm.e2e/with-agent-skills";
const LINK: &str = ".claude/skills/guide";
const BUILD_PACKAGE: &str = "@pnpm.e2e/with-agent-skills-and-build";
const NESTED_PACKAGE: &str = "@pnpm.e2e/with-nested-agent-skills";
const NESTED_LINK: &str = ".claude/skills/migrate";
const TWO_SKILLS_PACKAGE: &str = "@pnpm.e2e/with-two-skills";
const TWO_SKILLS_GUIDE: &str = ".claude/skills/guide";
const TWO_SKILLS_MIGRATE: &str = ".claude/skills/migrate";

/// `pnpm` rooted at `workspace`, with no agent identifying itself and no
/// ambient pnpm settings.
fn pnpm(workspace: &Path) -> Command {
    let mut command =
        Command::cargo_bin("pnpm").expect("find the pnpm binary").without_ambient_pnpm_config();
    for var in [
        "CLAUDECODE",
        "CLAUDE_CODE",
        "CURSOR_AGENT",
        "GEMINI_CLI",
        "ANTIGRAVITY_AGENT",
        "COPILOT_AGENT",
        "COPILOT_CLI",
        "CODEX_THREAD_ID",
        "CODEX_SANDBOX",
        "AI_AGENT",
    ] {
        command = command.without_env(var);
    }
    command.with_current_dir(workspace)
}

/// [`pnpm`], reading `config_yaml` as the global `config.yaml`.
fn pnpm_with_global_config(workspace: &Path, config_yaml: &str) -> Command {
    let config_home = workspace
        .parent()
        .expect("workspace has a parent")
        .join("config-home");
    fs::create_dir_all(&config_home).expect("create the global config dir");
    fs::write(config_home.join("config.yaml"), config_yaml).expect("write the global config.yaml");
    pnpm(workspace).with_env("PNPM_CONFIG_HOME", config_home)
}

/// A project that depends on `package`, a package shipping agent skills on
/// the mocked registry, and has a `.claude/skills` directory, with
/// `workspace_yaml` as its settings.
fn project(
    package: &str,
    workspace_yaml: &str,
) -> (CommandTempCwd<AddMockedRegistry>, std::path::PathBuf) {
    let harness = CommandTempCwd::init().add_mocked_registry();
    let workspace = harness.workspace.clone();
    let package_json = serde_json::json!({ "devDependencies": { package: "1.0.0" } });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");
    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let existing = fs::read_to_string(&yaml_path).unwrap_or_default();
    fs::write(&yaml_path, format!("{existing}{workspace_yaml}"))
        .expect("write pnpm-workspace.yaml");
    fs::create_dir_all(workspace.join(".claude/skills")).expect("create .claude/skills");
    (harness, workspace)
}

fn output_of(mut command: Command) -> String {
    let output = command
        .assert()
        .success()
        .get_output()
        .clone();
    String::from_utf8(output.stdout).expect("utf-8 stdout")
}

fn pending_skills(workspace: &Path) -> Option<Vec<String>> {
    pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(&workspace.join(
        "node_modules",
    ))
    .expect("read .modules.yaml")
    .expect(".modules.yaml exists")
    .pending_skills
    .map(|pending| {
        pending
            .into_iter()
            .map(|dep_path| dep_path.as_str().to_string())
            .collect()
    })
}

#[test]
fn install_records_unapproved_skills_and_links_nothing() {
    let (harness, workspace) = project(PACKAGE, "");

    let output = output_of(pnpm(&workspace).with_arg("install"));

    assert!(
        output.contains("Packages awaiting approval:\n  @pnpm.e2e/with-agent-skills  skills"),
        "{output}",
    );
    assert_eq!(pending_skills(&workspace), Some(vec![format!("{PACKAGE}@1.0.0")]));
    assert!(!workspace.join(LINK).exists());
    drop(harness);
}

#[test]
fn approve_links_the_skills_and_records_the_grant() {
    let (harness, workspace) = project(PACKAGE, "");
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();

    pnpm(&workspace)
        .with_args(["approve", PACKAGE])
        .assert()
        .success();

    let yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read yaml");
    assert!(
        yaml.contains("permissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: true\n"),
        "{yaml}",
    );
    assert!(
        workspace
            .join(LINK)
            .join("SKILL.md")
            .is_file(),
    );
    assert!(
        workspace
            .join(LINK)
            .join("reference.md")
            .is_file(),
    );
    let entries: Vec<String> = fs::read_dir(workspace.join(".claude/skills"))
        .expect("read .claude/skills")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(entries.len(), 2, "only the guide skill and the .gitignore: {entries:?}");
    assert_eq!(
        fs::read_to_string(workspace.join(".claude/skills/.gitignore")).expect("read .gitignore"),
        "# pnpm\n/guide\n# pnpm end\n",
    );
    assert_eq!(pending_skills(&workspace), None);

    let list = output_of(pnpm(&workspace).with_arg("permissions"));
    assert_eq!(list, "Granted:\n  @pnpm.e2e/with-agent-skills  skills\n");
    drop(harness);
}

#[test]
fn permissions_check_finds_skills_without_a_workspace_manifest() {
    let (harness, workspace) = project(PACKAGE, "");
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();
    pnpm(&workspace)
        .with_args(["approve", &format!("!{PACKAGE}")])
        .assert()
        .success();
    assert_eq!(pending_skills(&workspace), None);

    fs::remove_file(workspace.join("pnpm-workspace.yaml"))
        .expect("remove the denied permission and workspace manifest");
    let output = pnpm(&workspace)
        .with_args(["permissions", "check"])
        .assert()
        .failure()
        .get_output()
        .clone();
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.contains("Packages awaiting approval:"), "{output}");
    assert!(output.contains(PACKAGE) && output.contains("skills"), "{output}");
    assert_eq!(pending_skills(&workspace), None);
    drop(harness);
}

#[test]
fn approve_recovers_skills_discovered_after_removing_a_denial() {
    let (harness, workspace) =
        project(PACKAGE, "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: false\n");
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(pending_skills(&workspace), None);

    fs::write(workspace.join("pnpm-workspace.yaml"), "").expect("remove the denied permission");
    pnpm(&workspace)
        .with_args(["permissions", "check"])
        .assert()
        .failure();

    pnpm(&workspace)
        .with_args(["approve", "--all"])
        .assert()
        .success();
    assert!(
        workspace
            .join(LINK)
            .join("SKILL.md")
            .is_file(),
    );
    assert_eq!(pending_skills(&workspace), None);
    pnpm(&workspace)
        .with_args(["permissions", "check"])
        .assert()
        .success();
    drop(harness);
}

#[test]
fn a_bare_denial_withdraws_a_build_grant_next_to_rediscovered_skills() {
    let (harness, workspace) = project(
        PACKAGE,
        "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    build: true\n    skills: false\n",
    );
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(pending_skills(&workspace), None);

    fs::write(
        workspace.join("pnpm-workspace.yaml"),
        "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    build: true\n",
    )
    .expect("remove the skills denial");
    pnpm(&workspace)
        .with_args(["approve", &format!("!{PACKAGE}")])
        .assert()
        .success();

    let yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read yaml");
    assert!(yaml.contains("build: false") && yaml.contains("skills: false"), "{yaml}");
    drop(harness);
}

#[test]
fn listing_a_deferred_build_and_skills_leaves_the_install_untouched() {
    let (harness, workspace) = project(BUILD_PACKAGE, "");
    pnpm(&workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();

    let policy = workspace.join("pnpm-workspace.yaml");
    let modules = workspace.join("node_modules/.modules.yaml");
    let before = [fs::read(&policy).unwrap(), fs::read(&modules).unwrap()];
    let output = output_of(
        pnpm(&workspace)
            .with_env("CI", "false")
            .with_args(["permissions", "list", "--json", "--status=pending"]),
    );
    let report: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(
        report["pending"],
        serde_json::json!([
            {"selector":BUILD_PACKAGE, "capability":"build"},
            {"selector":BUILD_PACKAGE, "capability":"skills"}
        ]),
    );
    assert_eq!([fs::read(policy).unwrap(), fs::read(modules).unwrap()], before);
    assert!(!workspace.join(LINK).exists());
    drop(harness);
}

#[test]
fn a_bare_denial_covers_undecided_skills_next_to_a_deferred_build() {
    let (harness, workspace) = project(
        BUILD_PACKAGE,
        "permissions:\n  '@pnpm.e2e/with-agent-skills-and-build':\n    skills: false\n",
    );
    pnpm(&workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    assert_eq!(pending_skills(&workspace), None);

    fs::write(workspace.join("pnpm-workspace.yaml"), "").expect("remove the skills denial");
    pnpm(&workspace)
        .with_args(["approve", &format!("!{BUILD_PACKAGE}")])
        .assert()
        .success();

    let yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read yaml");
    assert!(
        yaml.contains(&format!("'{BUILD_PACKAGE}': false")) && yaml.contains("skills: false"),
        "{yaml}",
    );
    pnpm(&workspace)
        .with_args(["permissions", "check"])
        .assert()
        .success();
    drop(harness);
}

#[test]
fn an_approval_grants_the_named_capabilities_next_to_a_deferred_build() {
    let (harness, workspace) = project(
        BUILD_PACKAGE,
        "permissions:\n  '@pnpm.e2e/with-agent-skills-and-build':\n    skills: false\n",
    );
    pnpm(&workspace)
        .with_args(["install", "--ignore-scripts"])
        .assert()
        .success();
    assert_eq!(pending_skills(&workspace), None);

    fs::write(workspace.join("pnpm-workspace.yaml"), "").expect("remove the skills denial");
    pnpm(&workspace)
        .with_args(["approve", "--capability=build,skills", BUILD_PACKAGE])
        .assert()
        .success();

    let yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read yaml");
    assert!(yaml.contains(&format!("'{BUILD_PACKAGE}': true")), "{yaml}");
    assert!(
        workspace
            .join(LINK)
            .join("SKILL.md")
            .is_file(),
    );
    pnpm(&workspace)
        .with_args(["permissions", "check"])
        .assert()
        .success();
    drop(harness);
}

#[test]
fn install_links_approved_skills_and_prunes_revoked_ones() {
    let (harness, workspace) =
        project(PACKAGE, "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: true\n");

    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(
        workspace
            .join(LINK)
            .join("SKILL.md")
            .is_file(),
    );

    assert_eq!(
        pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(&workspace.join(
            "node_modules"
        ),)
        .unwrap()
        .unwrap()
        .linked_skills,
        Some(vec![LINK.to_string()]),
    );

    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml =
        fs::read_to_string(&yaml_path).expect("read yaml").replace("skills: true", "skills: false");
    fs::write(&yaml_path, yaml).expect("write yaml");
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(!workspace.join(LINK).exists());
    assert_eq!(pending_skills(&workspace), None);
    drop(harness);
}

#[test]
fn skills_gitignore_false_keeps_the_block_out_until_turned_back_on() {
    let (harness, workspace) =
        project(PACKAGE, "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: true\n");
    let gitignore = workspace.join(".claude/skills/.gitignore");

    pnpm(&workspace)
        .with_args(["install", "--config.skills.gitignore=false"])
        .assert()
        .success();
    let link = workspace.join(LINK).join("SKILL.md");
    assert!(link.is_file());
    assert!(!gitignore.exists());

    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(&gitignore).expect("read the .gitignore"),
        "# pnpm\n/guide\n# pnpm end\n",
    );

    pnpm(&workspace)
        .with_args(["install", "--config.skills.gitignore=false"])
        .assert()
        .success();

    assert!(link.is_file());
    assert!(!gitignore.exists());
    drop(harness);
}

#[test]
fn install_links_skills_nested_in_category_directories() {
    let (harness, workspace) = project(
        NESTED_PACKAGE,
        "permissions:\n  '@pnpm.e2e/with-nested-agent-skills':\n    skills: true\n",
    );

    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(
        workspace
            .join(NESTED_LINK)
            .join("SKILL.md")
            .is_file(),
        "{NESTED_LINK} links the skill in the engineering category directory",
    );

    let yaml_path = workspace.join("pnpm-workspace.yaml");
    let yaml =
        fs::read_to_string(&yaml_path).expect("read yaml").replace("skills: true", "skills: false");
    fs::write(&yaml_path, yaml).expect("write yaml");
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(!workspace.join(NESTED_LINK).exists());
    drop(harness);
}

#[test]
fn agents_named_by_the_environment_get_their_directories() {
    for (env_var, dir) in [
        ("CLAUDECODE", ".claude/skills"),
        ("ANTIGRAVITY_AGENT", ".agents/skills"),
        ("COPILOT_AGENT", ".github/skills"),
    ] {
        let (harness, workspace) =
            project(PACKAGE, "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: true\n");
        fs::remove_dir_all(workspace.join(".claude")).expect("remove .claude");

        pnpm(&workspace)
            .with_env(env_var, "1")
            .with_arg("install")
            .assert()
            .success();

        assert!(
            workspace
                .join(dir)
                .join("guide")
                .join("SKILL.md")
                .is_file(),
            "skill linked for {env_var} in {dir}",
        );
        drop(harness);
    }
}

#[test]
fn an_approved_skill_without_a_directory_does_not_fail_the_install() {
    let (harness, workspace) =
        project(PACKAGE, "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: true\n");
    fs::remove_dir_all(workspace.join(".claude")).expect("remove .claude");

    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();
    pnpm(&workspace)
        .with_arg("ci")
        .assert()
        .success();
    assert!(!workspace.join(".claude").exists());
    assert_eq!(pending_skills(&workspace), None);
    fs::create_dir_all(workspace.join(".claude/skills")).expect("create agent directory");
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(
        workspace
            .join(LINK)
            .join("SKILL.md")
            .is_file(),
    );
    drop(harness);
}

#[test]
fn install_links_only_the_skills_listed_in_the_permission() {
    let (harness, workspace) = project(
        TWO_SKILLS_PACKAGE,
        "permissions:\n  '@pnpm.e2e/with-two-skills':\n    skills: [guide]\n",
    );

    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(
        workspace
            .join(TWO_SKILLS_GUIDE)
            .join("SKILL.md")
            .is_file(),
        "the listed skill links",
    );
    assert!(!workspace.join(TWO_SKILLS_MIGRATE).exists(), "the unlisted skill stays unlinked");
    drop(harness);
}

#[test]
fn approve_links_into_the_globally_configured_directories() {
    let (harness, workspace) = project(TWO_SKILLS_PACKAGE, "");
    let global_config = "skills:\n  dirs:\n    - .claude/skills\n";
    fs::create_dir_all(workspace.join(".cursor/skills")).expect("create .cursor/skills");
    pnpm_with_global_config(&workspace, global_config)
        .with_arg("install")
        .assert()
        .success();
    assert_eq!(pending_skills(&workspace), Some(vec![format!("{TWO_SKILLS_PACKAGE}@1.0.0")]));

    pnpm_with_global_config(&workspace, global_config)
        .with_args(["approve", TWO_SKILLS_PACKAGE])
        .assert()
        .success();

    assert!(
        workspace
            .join(TWO_SKILLS_GUIDE)
            .join("SKILL.md")
            .is_file(),
    );
    assert!(
        workspace
            .join(TWO_SKILLS_MIGRATE)
            .join("SKILL.md")
            .is_file(),
    );
    let modules = pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(
        &workspace.join("node_modules"),
    )
    .unwrap()
    .unwrap();
    let linked = modules.linked_skills.expect("linked skills recorded");
    assert!(
        linked
            .iter()
            .all(|link| link.starts_with(".claude/skills/")),
        "links follow the recorded directories: {linked:?}",
    );
    let cursor_entries: Vec<String> = fs::read_dir(workspace.join(".cursor/skills"))
        .expect("read .cursor/skills")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(cursor_entries.is_empty(), "the unrecorded directory stays empty: {cursor_entries:?}");
    drop(harness);
}

#[test]
fn install_creates_the_project_skill_directory_on_a_fresh_clone() {
    let (harness, workspace) = project(
        PACKAGE,
        "skills:\n  dirs:\n    - .cursor/skills\npermissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: true\n",
    );

    fs::remove_dir_all(workspace.join(".claude")).expect("remove the detected agent directory");

    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(workspace.join(".cursor/skills/guide/SKILL.md").is_file());
    drop(harness);
}

#[test]
fn an_empty_global_skills_dirs_turns_agent_skills_off() {
    let (harness, workspace) = project(PACKAGE, "");

    let output =
        output_of(pnpm_with_global_config(&workspace, "skills:\n  dirs: []\n").with_arg("install"));

    assert!(!output.contains("awaiting approval"), "{output}");
    assert_eq!(pending_skills(&workspace), None);
    drop(harness);
}

#[test]
fn approve_skips_pending_skills_once_agent_skills_are_off() {
    let (harness, workspace) = project(PACKAGE, "");
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(pending_skills(&workspace).is_some());

    let output = output_of(
        pnpm_with_global_config(&workspace, "skills:\n  dirs: []\n")
            .with_args(["approve", "--all"]),
    );

    assert!(output.contains("There are no packages awaiting approval"), "{output}");
    let yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read yaml");
    assert!(!yaml.contains("permissions"), "{yaml}");
    drop(harness);
}

#[test]
fn denying_a_pending_skill_while_agent_skills_are_off_keeps_the_build_grant() {
    let (harness, workspace) =
        project(PACKAGE, "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    build: true\n");
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(pending_skills(&workspace).is_some());

    pnpm_with_global_config(&workspace, "skills:\n  dirs: []\n")
        .with_args(["approve", &format!("!{PACKAGE}")])
        .assert()
        .success();

    let yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read yaml");
    assert!(
        yaml.contains("'@pnpm.e2e/with-agent-skills':\n    build: true\n    skills: false\n"),
        "{yaml}",
    );
    drop(harness);
}

#[test]
fn an_empty_project_skills_dirs_outranks_a_global_list() {
    let (harness, workspace) = project(
        PACKAGE,
        "skills:\n  dirs: []\npermissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: true\n",
    );

    pnpm_with_global_config(&workspace, "skills:\n  dirs:\n    - .claude/skills\n")
        .with_arg("install")
        .assert()
        .success();

    assert!(!workspace.join(LINK).exists());
    drop(harness);
}

#[test]
fn approve_builds_writes_into_an_existing_permissions_block() {
    let (harness, workspace) = project(
        PACKAGE,
        "strictDepBuilds: false\npermissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: false\n",
    );
    let package_json = serde_json::json!({
        "dependencies": { "@pnpm.e2e/install-script-example": "1.0.0" },
        "devDependencies": { PACKAGE: "1.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();

    pnpm(&workspace)
        .with_args(["approve-builds", "@pnpm.e2e/install-script-example"])
        .assert()
        .success();

    let yaml = fs::read_to_string(workspace.join("pnpm-workspace.yaml")).expect("read yaml");
    assert!(yaml.contains("  '@pnpm.e2e/install-script-example':\n    build: true\n"), "{yaml}");
    assert!(!yaml.contains("allowBuilds"), "{yaml}");
    drop(harness);
}

#[test]
fn repeat_install_links_into_a_new_agent_dir() {
    let (harness, workspace) =
        project(PACKAGE, "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: true\n");
    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();
    fs::create_dir_all(workspace.join(".cursor/skills")).expect("create .cursor/skills");

    pnpm(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(workspace.join(".cursor/skills/guide/SKILL.md").is_file());
    drop(harness);
}

#[test]
fn peer_variants_keep_one_link_target_and_replace_unrecorded_links() {
    let (harness, workspace) = project(
        PACKAGE,
        concat!(
            "packages:\n  - packages/*\n",
            "dedupePeerDependents: false\n",
            "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: true\n",
            "packageExtensions:\n  '@pnpm.e2e/with-agent-skills@*':\n",
            "    peerDependencies:\n      '@pnpm.e2e/peer-a': '*'\n",
        ),
    );
    let app = workspace.join("packages/app");
    fs::create_dir_all(&app).unwrap();
    let modules_dir = workspace.join("node_modules");
    let install = |root_peer: &str, app_peer: &str, link: &str| {
        for (dir, name, peer) in [(&workspace, "root", root_peer), (&app, "app", app_peer)] {
            let manifest = serde_json::json!({
                "name": name,
                "dependencies": { PACKAGE: "1.0.0", "@pnpm.e2e/peer-a": peer },
            });
            fs::write(dir.join("package.json"), manifest.to_string()).unwrap();
        }
        pnpm(&workspace)
            .with_args(["install", "--no-frozen-lockfile"])
            .assert()
            .success();
        fs::canonicalize(workspace.join(link)).unwrap()
    };

    let first = install("1.0.0", "1.0.1", LINK);
    let swapped = install("1.0.1", "1.0.0", LINK);
    assert_eq!(first, swapped, "swapping which importer has which variant keeps the target");

    let mut modules =
        pnpm_modules_yaml::read_modules_manifest::<pnpm_modules_yaml::Host>(&modules_dir)
            .unwrap()
            .unwrap();
    assert_eq!(modules.linked_skills, Some(vec![LINK.to_string()]));
    modules.linked_skills = None;
    pnpm_modules_yaml::write_modules_manifest::<pnpm_modules_yaml::Host>(&modules_dir, modules)
        .unwrap();

    let after_peer_change = install("1.0.1", "1.0.1", LINK);
    assert_ne!(after_peer_change, first);
    assert!(first.is_dir(), "the variant that left the lockfile is still installed");
    drop(harness);
}

/// `approve-builds` prints no `Done in ...` footer, so the approval notice
/// that append-only output holds until the end of the command is printed
/// when the command finishes.
#[test]
fn approve_builds_reports_skills_still_awaiting_approval_in_append_only_output() {
    let (harness, workspace) = project(PACKAGE, "strictDepBuilds: false\n");
    let package_json = serde_json::json!({
        "dependencies": { "@pnpm.e2e/install-script-example": "1.0.0" },
        "devDependencies": { PACKAGE: "1.0.0" },
    });
    fs::write(workspace.join("package.json"), package_json.to_string())
        .expect("write package.json");
    output_of(pnpm(&workspace).with_arg("install"));

    let output = output_of(
        pnpm(&workspace)
            .with_env("CI", "true")
            .with_args(["approve-builds", "--all", "--reporter=append-only"]),
    );

    assert!(
        output.contains("Packages awaiting approval:\n  @pnpm.e2e/with-agent-skills  skills"),
        "{output}",
    );
    assert_eq!(output.matches("Packages awaiting approval:").count(), 1, "{output}");
    drop(harness);
}

#[test]
fn repository_approval_links_a_pending_git_skill_across_updates() {
    let harness = CommandTempCwd::init();
    let workspace = &harness.workspace;
    let repo = GitRepoFixture::init(harness.root.path(), "sample");
    repo.write_file("package.json", r#"{"name":"sample","version":"1.0.0"}"#);
    let skill = "skills/sample-guide/SKILL.md";
    repo.write_file(skill, "---\nname: sample-guide\n---\nFirst revision");
    let commit = repo.commit("first revision");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": { "sample": repo.git_url_at("main") },
        })
        .to_string(),
    )
    .unwrap();
    let settings = workspace.join("pnpm-workspace.yaml");
    fs::write(&settings, "saveExact: true\n").unwrap();
    let pnpm = |workspace: &Path| {
        pnpm(workspace).with_env("PNPM_CONFIG_SKILLS_DIRS", r#"[".agents/skills"]"#)
    };
    pnpm(workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(pending_skills(workspace).is_some());
    let selector = format!("sample@git+{}", repo.file_url());
    let original_settings = fs::read(&settings).unwrap();
    let exact = format!("{selector}#{commit}");
    for invalid in ["sample", &format!("!{selector}#main")] {
        let rejected = pnpm(workspace)
            .with_args(["approve", &selector, invalid])
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&rejected.get_output().stderr);
        assert!(stderr.contains("ERR_PNPM_APPROVE_BUILDS_EXACT_SELECTOR_REQUIRED"), "{stderr}");
        assert!(stderr.contains(&format!("{selector},")), "{stderr}");
        assert!(stderr.contains(&exact), "{stderr}");
        assert_eq!(fs::read(&settings).unwrap(), original_settings);
        assert!(pending_skills(workspace).is_some());
    }
    let output = output_of(pnpm(workspace).with_args(["approve", &selector]));
    assert!(!output.contains("not awaiting approval"), "{output}");
    let yaml: serde_json::Value =
        serde_saphyr::from_str(&fs::read_to_string(settings).unwrap()).unwrap();
    assert_eq!(yaml["permissions"][&selector]["skills"], true);
    assert!(pending_skills(workspace).is_none());
    let updated = "---\nname: sample-guide\n---\nUpdated revision";
    repo.write_file(skill, updated);
    let _ = repo.commit("update skill");
    pnpm(workspace)
        .with_args(["update", "sample"])
        .assert()
        .success();
    assert!(pending_skills(workspace).is_none());
    let linked =
        fs::read_to_string(workspace.join(".agents/skills/sample-guide/SKILL.md")).unwrap();
    assert!(linked.lines().eq(updated.lines()));
}
