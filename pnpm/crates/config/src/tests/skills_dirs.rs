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
fn a_project_list_is_refused() {
    let config = load_with_auth_file("", Some("skills:\n  dirs:\n    - .cursor/skills\n"));
    assert_eq!(config.skills_dirs, None);
    assert_eq!(config.workspace_key_issues.refused, ["skills.dirs"]);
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
