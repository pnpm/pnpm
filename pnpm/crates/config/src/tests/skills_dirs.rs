use super::load_with_auth_file;
use pretty_assertions::assert_eq;

const GLOBAL_DIRS: &str = "skills:\n  dirs:\n    - .claude/skills\n";

fn dirs(values: &[&str]) -> Vec<String> {
    values
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn the_global_config_names_the_skill_directories() {
    let config = load_with_auth_file(GLOBAL_DIRS, None);
    assert_eq!(config.skills_dirs, Some(dirs(&[".claude/skills"])));
}

#[test]
fn a_project_list_supplies_the_default_directories() {
    let config = load_with_auth_file("", Some("skills:\n  dirs:\n    - .cursor/skills\n"));
    assert_eq!(config.skills_dirs, Some(dirs(&[".cursor/skills"])));
    assert!(config.workspace_key_issues.refused.is_empty());
}

#[test]
fn a_project_list_does_not_replace_the_global_one() {
    let config = load_with_auth_file(GLOBAL_DIRS, Some("skills:\n  dirs:\n    - .cursor/skills\n"));
    assert_eq!(config.skills_dirs, Some(dirs(&[".claude/skills"])));
    assert_eq!(
        config.explicit_settings.get("skills"),
        Some(&serde_json::json!({ "dirs": [".claude/skills"] })),
    );
}

#[test]
fn an_empty_project_list_turns_agent_skills_off() {
    let config = load_with_auth_file(GLOBAL_DIRS, Some("skills:\n  dirs: []\n"));
    assert_eq!(config.skills_dirs, Some(dirs(&[])));
    assert!(config.workspace_key_issues.refused.is_empty());
}

#[test]
fn a_project_list_inherits_the_global_gitignore_setting_in_config_get() {
    let config = load_with_auth_file("skills:\n  gitignore: false\n", Some(GLOBAL_DIRS));
    assert_eq!(
        config.explicit_settings.get("skills"),
        Some(&serde_json::json!({ "dirs": [".claude/skills"], "gitignore": false })),
    );
}

#[test]
fn a_project_turns_the_gitignore_listing_off() {
    let config =
        load_with_auth_file("skills:\n  gitignore: true\n", Some("skills:\n  gitignore: false\n"));
    assert_eq!(config.skills_gitignore, Some(false));
    assert!(!config.lists_skill_links_in_gitignore());
    assert!(config.workspace_key_issues.refused.is_empty());
}

#[test]
fn a_global_opt_out_preserves_the_project_gitignore_setting() {
    let config = load_with_auth_file(
        "skills:\n  dirs: []\n",
        Some("skills:\n  dirs:\n    - .cursor/skills\n  gitignore: false\n"),
    );
    assert_eq!(config.skills_dirs, Some(Vec::new()));
    assert_eq!(config.skills_gitignore, Some(false));
    assert!(config.workspace_key_issues.refused.is_empty());
}

#[test]
fn global_packages_are_always_listed_in_the_gitignore() {
    let config = crate::Config {
        skills_gitignore: Some(false),
        agent_skills_target_root: Some(std::path::PathBuf::from("/home/user")),
        ..crate::Config::default()
    };
    assert!(config.lists_skill_links_in_gitignore());
}
