use crate::{
    AllowBuild,
    Config,
    NAMED_UNRECOGNIZED_SETTINGS,
    SkillsPermission,
    WorkspaceSettings,
};
use pretty_assertions::assert_eq;
use std::{
    collections::HashMap,
    path::Path,
};

fn parse(yaml: &str) -> WorkspaceSettings {
    serde_saphyr::from_str(yaml).expect("parse pnpm-workspace.yaml")
}

fn applied(yaml: &str) -> Config {
    let mut config = Config::default();
    parse(yaml).apply_to(&mut config, Path::new("/workspace"));
    config
}

#[test]
fn folds_build_permissions_into_allow_builds() {
    let config = applied(
        "allowBuilds:\n  esbuild: true\n  sharp: false\npermissions:\n  sharp:\n    build: true\n  drizzle-kit:\n    build: false\n    skills: true\n",
    );
    assert_eq!(
        config.allow_builds,
        HashMap::from([
            ("esbuild".to_string(), true),
            ("sharp".to_string(), true),
            ("drizzle-kit".to_string(), false),
        ]),
    );
    assert_eq!(
        config.allow_skills,
        HashMap::from([("drizzle-kit".to_string(), SkillsPermission::All(true))]),
    );
    assert_eq!(
        config.allow_builds_from_permissions,
        HashMap::from([("sharp".to_string(), true), ("drizzle-kit".to_string(), false)]),
    );
}

#[test]
fn a_layer_replacing_allow_builds_drops_earlier_permission_decisions() {
    let mut config = applied("permissions:\n  drizzle-kit:\n    build: false\n");
    parse("allowBuilds:\n  esbuild: true\n").apply_to(&mut config, Path::new("/workspace"));
    assert_eq!(config.allow_builds, HashMap::from([("esbuild".to_string(), true)]));
    assert_eq!(config.allow_builds_from_permissions, HashMap::new());
}

#[test]
fn skill_choices_are_recorded_as_chosen() {
    let config = applied("permissions:\n  drizzle-kit:\n    skills: [guide, migrate]\n");
    assert_eq!(
        config.allow_skills,
        HashMap::from([(
            "drizzle-kit".to_string(),
            SkillsPermission::Chosen(vec!["guide".to_string(), "migrate".to_string()]),
        )]),
    );
    let denied = applied("permissions:\n  drizzle-kit:\n    skills: false\n");
    assert_eq!(
        denied.allow_skills,
        HashMap::from([("drizzle-kit".to_string(), SkillsPermission::All(false))]),
    );
}

#[test]
fn undecided_permissions_decide_nothing() {
    let config = applied("permissions:\n  esbuild:\n    build: set this to true or false\n");
    assert_eq!(config.allow_builds, HashMap::new());
}

#[test]
fn skills_permission_queries() {
    let all_true = SkillsPermission::All(true);
    assert_eq!(all_true.as_all(), Some(true));
    assert!(all_true.links_any());
    assert!(all_true.links_skill("guide"));

    let all_false = SkillsPermission::All(false);
    assert_eq!(all_false.as_all(), Some(false));
    assert!(!all_false.links_any());
    assert!(!all_false.links_skill("guide"));

    let chosen = SkillsPermission::Chosen(vec!["guide".to_string()]);
    assert_eq!(chosen.as_all(), None);
    assert!(chosen.links_any());
    assert!(chosen.links_skill("guide"));
    assert!(!chosen.links_skill("migrate"));

    let empty_chosen = SkillsPermission::Chosen(Vec::new());
    assert!(!empty_chosen.links_any());
}

#[test]
fn resolved_settings_maps_allow_skills() {
    let mut config = Config::default();
    config.allow_skills.insert(
        "drizzle-kit".to_string(),
        SkillsPermission::Chosen(vec!["guide".to_string()]),
    );
    let resolved = WorkspaceSettings::from_resolved(&config);
    let permissions = resolved.permissions.unwrap();
    assert_eq!(
        permissions
            .rules()
            .get("drizzle-kit")
            .and_then(|entry| entry.skills.clone()),
        Some(SkillsPermission::Chosen(vec!["guide".to_string()])),
    );
}

#[test]
fn applies_skills_dirs() {
    let config = applied("skills:\n  dirs:\n    - .claude/skills\n");
    assert_eq!(config.skills_dirs, Some(vec![".claude/skills".to_string()]));
    let config = applied("skills:\n  dirs: []\n");
    assert_eq!(config.skills_dirs, Some(Vec::new()));
}

#[test]
fn names_a_bounded_number_of_unknown_capabilities() {
    let capabilities = (0..=NAMED_UNRECOGNIZED_SETTINGS)
        .map(|index| format!("    cap{index}: true\n"))
        .collect::<Vec<_>>()
        .concat();
    let yaml = format!("permissions:\n  esbuild:\n{capabilities}");
    let mut settings = parse(&yaml);
    settings.collect_key_issues(&yaml);
    let report = settings.key_issues.unrecognized_permissions;
    assert_eq!(report.named.len(), NAMED_UNRECOGNIZED_SETTINGS);
    assert_eq!(report.total, NAMED_UNRECOGNIZED_SETTINGS + 1);
}

#[test]
fn names_the_unknown_capabilities() {
    let yaml = "permissions:\n  esbuild:\n    build: true\n    mcp: true\n";
    let mut settings = parse(yaml);
    settings.collect_key_issues(yaml);
    assert_eq!(settings.key_issues.unrecognized_permissions.named, ["permissions['esbuild'].mcp"]);
    assert_eq!(settings.key_issues.unrecognized_permissions.total, 1);
    let permissions = settings.permissions.expect("permissions").into_rules();
    assert_eq!(permissions["esbuild"].build, Some(AllowBuild::Decided(true)));
    assert!(permissions["esbuild"].unknown.is_empty());
}

#[test]
fn decided_build_approvals_prefers_permissions() {
    let settings =
        parse("allowBuilds:\n  esbuild: false\npermissions:\n  esbuild:\n    build: true\n");
    assert_eq!(
        settings.decided_build_approvals(),
        Some(HashMap::from([("esbuild".to_string(), true)])),
    );
    assert_eq!(settings.decided_skill_approvals(), Some(HashMap::new()));
    assert_eq!(parse("{}").decided_build_approvals(), None);
}

#[test]
fn keeps_capability_decisions_for_packages_named_rules_and_unused() {
    let config = applied("permissions: {rules: {build: false}, unused: {skills: true}}");
    assert_eq!(config.allow_builds.get("rules"), Some(&false));
    assert_eq!(config.allow_skills.get("unused"), Some(&SkillsPermission::All(true)));
}

#[test]
fn rejects_packages_beside_a_rules_section() {
    let yaml = "permissions: {rules: {example: {build: true}}, misplaced: {build: true}}";
    assert!(serde_saphyr::from_str::<WorkspaceSettings>(yaml).is_err(), "{yaml}");
}

#[test]
fn applies_the_prune_permissions_policy() {
    let config = applied("permissions: {rules: {}, unused: prune}");
    assert_eq!(
        config.unused_permissions_policy,
        pnpm_workspace::map_settings::UnusedPermissionsPolicy::Prune,
    );
}

#[test]
fn empty_rules_beside_a_package_keeps_its_permission() {
    let config = applied("permissions: {rules: {}, example: {build: true}}");
    assert_eq!(config.allow_builds.get("example"), Some(&true));
}

#[test]
fn replacing_permissions_without_a_policy_restores_warnings() {
    use pnpm_workspace::map_settings::UnusedPermissionsPolicy;
    for replacement in ["permissions: {rules: {}}", "permissions: {example: {skills: true}}"] {
        let mut config = applied("permissions: {rules: {}, unused: ignore}");
        parse("{}").apply_to(&mut config, Path::new("/workspace"));
        assert_eq!(config.unused_permissions_policy, UnusedPermissionsPolicy::Ignore);
        parse(replacement).apply_to(&mut config, Path::new("/workspace"));
        assert_eq!(config.unused_permissions_policy, UnusedPermissionsPolicy::Warn);
    }
}

#[test]
fn parses_boolean_word_keys_in_permissions_rules_and_flat() {
    for word in ["on", "off", "yes", "no", "y", "n", "true", "false"] {
        for unused in ["", "  unused: ignore\n", "  unused: null\n"] {
            let section_yaml = format!(
                "permissions:\n{unused}  rules:\n    {word}:\n      build: true\n      skills: [guide]\n",
            );
            let settings = parse(&section_yaml);
            let permissions = settings.permissions.as_ref().expect("permissions present");
            assert!(permissions.section().is_some(), "expected section for {word}");
            assert_eq!(permissions.rules()[word].build, Some(AllowBuild::Decided(true)));
            assert_eq!(
                permissions.rules()[word].skills,
                Some(SkillsPermission::Chosen(vec!["guide".to_string()])),
            );
        }

        let flat_yaml = format!("permissions:\n  {word}:\n    build: false\n");
        let flat_settings = parse(&flat_yaml);
        let flat_permissions = flat_settings.permissions.as_ref().expect("permissions present");
        assert!(flat_permissions.section().is_none(), "expected flat for {word}");
        assert_eq!(flat_permissions.rules()[word].build, Some(AllowBuild::Decided(false)));
    }
}

#[test]
fn deny_capabilities_persists_across_layers_and_turns_off_features() {
    let mut config = applied("denyCapabilities:\n  - skills\n");
    assert!(config.agent_skills_turned_off());
    assert!(!config.builds_denied());

    parse("denyCapabilities: []\n").apply_to(&mut config, Path::new("/workspace"));
    assert!(config.agent_skills_turned_off());

    parse("denyCapabilities:\n  - build\n").apply_to(&mut config, Path::new("/workspace"));
    assert!(config.agent_skills_turned_off());
    assert!(config.builds_denied());

    assert!(crate::WorkspaceSettings::reset_setting_to_default::<crate::Host>(
        &mut config,
        &crate::Config::default(),
        "denyCapabilities",
        Path::new("/workspace"),
    ));
    assert!(config.agent_skills_turned_off());
    assert!(config.builds_denied());
}
