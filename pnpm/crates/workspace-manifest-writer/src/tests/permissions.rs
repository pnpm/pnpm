use crate::{
    PermissionValue,
    WORKSPACE_MANIFEST_FILENAME,
};
use pnpm_config::{
    SkillsPermission,
    SkillsPermission::All,
};
use std::fs;
use tempfile::TempDir;

fn run(original: Option<&str>, entries: &[(&str, PermissionValue)]) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    crate::set_permissions(
        dir.path(),
        entries
            .iter()
            .map(|(name, value)| (*name, value.clone())),
    )
    .expect("update succeeds");
    fs::read_to_string(&path).ok()
}

fn build(allowed: bool) -> PermissionValue {
    PermissionValue::Build(allowed)
}

fn all(allowed: bool) -> PermissionValue {
    PermissionValue::Skills(All(allowed))
}

fn chosen(skills: &[&str]) -> PermissionValue {
    PermissionValue::Skills(SkillsPermission::Chosen(
        skills
            .iter()
            .map(ToString::to_string)
            .collect(),
    ))
}

#[test]
fn build_decisions_go_to_permissions_without_a_permissions_block() {
    let out =
        run(Some("packages:\n  - pkgs/*\n"), &[("esbuild", build(true)), ("sharp", build(false))]);
    assert_eq!(
        out.as_deref(),
        Some(
            "packages:\n  - pkgs/*\npermissions:\n  esbuild:\n    build: true\n  sharp:\n    build: false\n"
        ),
    );
}

#[test]
fn build_decisions_migrate_only_the_recorded_allow_builds_entries() {
    let out = run(
        Some("allowBuilds:\n  esbuild: false\n  sharp: true\n"),
        &[("esbuild", build(true)), ("@acme/kit", build(false))],
    );
    assert_eq!(
        out.as_deref(),
        Some(
            "allowBuilds:\n  sharp: true\npermissions:\n  '@acme/kit':\n    build: false\n  esbuild:\n    build: true\n"
        ),
    );
}

#[test]
fn allow_builds_decisions_create_permissions() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    crate::set_allow_builds(dir.path(), [("esbuild", true)]).expect("update succeeds");
    assert_eq!(
        fs::read_to_string(path).expect("read manifest"),
        "permissions:\n  esbuild:\n    build: true\n",
    );
}

#[test]
fn skills_decisions_create_the_permissions_block() {
    let out = run(None, &[("drizzle-kit", build(true)), ("drizzle-kit", all(true))]);
    assert_eq!(
        out.as_deref(),
        Some("permissions:\n  drizzle-kit:\n    build: true\n    skills: true\n"),
    );
}

#[test]
fn build_decisions_join_an_existing_permissions_block() {
    let out = run(
        Some(
            "allowBuilds:\n  esbuild: false\n  sharp: true\n\npermissions:\n  drizzle-kit:\n    skills: true\n",
        ),
        &[("esbuild", build(true)), ("drizzle-kit", build(false)), ("@acme/kit", all(false))],
    );
    assert_eq!(
        out.as_deref(),
        Some(concat!(
            "allowBuilds:\n  sharp: true\n\n",
            "permissions:\n",
            "  '@acme/kit':\n    skills: false\n",
            "  drizzle-kit:\n    build: false\n    skills: true\n",
            "  esbuild:\n    build: true\n",
        )),
    );
}

#[test]
fn a_chosen_list_is_written_as_a_flow_list() {
    let out = run(None, &[("drizzle-kit", chosen(&["guide", "migrate"]))]);
    assert_eq!(
        out.as_deref(),
        Some("permissions:\n  drizzle-kit:\n    skills: [guide, migrate]\n"),
    );
}

#[test]
fn removes_allow_builds_when_its_last_entry_moves() {
    let out =
        run(Some("allowBuilds:\n  esbuild: false\npermissions: {}\n"), &[("esbuild", build(true))]);
    assert_eq!(out.as_deref(), Some("permissions: { esbuild: { build: true } }\n"));
}

#[test]
fn rewrites_a_changed_decision_in_place() {
    let original = "permissions:\n  foo:\n    skills: false # reviewed\n";
    assert_eq!(
        run(Some(original), &[("foo", all(true))]).as_deref(),
        Some("permissions:\n  foo:\n    skills: true # reviewed\n"),
    );
    assert_eq!(run(Some(original), &[("foo", all(false))]).as_deref(), Some(original));
}

#[test]
fn a_chosen_list_overwrites_a_hand_written_block() {
    let original = "permissions:\n  drizzle-kit:\n    skills:\n      - guide\n";
    assert_eq!(
        run(Some(original), &[("drizzle-kit", chosen(&["migrate"]))]).as_deref(),
        Some("permissions:\n  drizzle-kit:\n    skills: [migrate]\n"),
    );
}

#[test]
fn a_chosen_list_matching_the_recorded_one_is_a_no_op() {
    let original = "permissions:\n  drizzle-kit:\n    skills: [guide, migrate]\n";
    assert_eq!(
        run(Some(original), &[("drizzle-kit", chosen(&["guide", "migrate"]))]).as_deref(),
        Some(original),
    );
}

#[test]
fn rejects_a_control_character_in_a_chosen_skill_name() {
    let dir = TempDir::new().expect("temp dir");
    let err =
        crate::set_permissions(dir.path(), [("drizzle-kit", chosen(&["guide\ninjected: true"]))])
            .expect_err("refuse the write");
    assert!(err.to_string().contains("control character"), "{err:#}");
}

#[test]
fn skills_dirs_are_upserted_into_the_block() {
    let out = run_skills_dirs(
        Some("allowBuilds:\n  esbuild: true\n"),
        &[".claude/skills".to_string(), ".agents/skills".to_string()],
    );
    assert_eq!(
        out.as_deref(),
        Some(
            "allowBuilds:\n  esbuild: true\nskills:\n  dirs:\n    - .claude/skills\n    - .agents/skills\n"
        ),
    );
}

#[test]
fn skills_dirs_replace_an_existing_entry() {
    let out = run_skills_dirs(
        Some("skills:\n  dirs:\n    - .cursor/skills\n"),
        &[".claude/skills".to_string()],
    );
    assert_eq!(out.as_deref(), Some("skills:\n  dirs:\n    - .claude/skills\n"));
}

#[test]
fn identical_skills_dirs_are_a_no_op() {
    let original = "skills:\n  dirs:\n    - .claude/skills\n";
    assert_eq!(
        run_skills_dirs(Some(original), &[".claude/skills".to_string()]).as_deref(),
        Some(original),
    );
}

#[test]
fn no_dirs_drop_the_dirs_entry_and_the_block() {
    let out = run_skills_dirs(Some("skills:\n  dirs:\n    - .claude/skills\n"), &[]);
    assert_eq!(
        out.as_deref(),
        None,
        "an emptied manifest is removed, like every emptied root manifest",
    );
    assert_eq!(run_skills_dirs(None, &[]).as_deref(), None, "nothing to record, nothing written");
}

#[test]
fn an_absent_dirs_entry_is_not_removed() {
    let original = "skills:\n  other: value\n";
    assert_eq!(run_skills_dirs(Some(original), &[]).as_deref(), Some(original));
}

#[test]
fn rejects_a_control_character_in_a_skills_dir() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("config.yaml");
    let err = crate::set_global_skills_dirs(&path, &[".claude/skills\ninjected: true".to_string()])
        .expect_err("refuse the write");
    assert!(err.to_string().contains("control character"), "{err:#}");
}

#[test]
fn a_block_valued_hand_written_dirs_is_replaced() {
    let original = "skills:\n  dirs:\n    - .cursor/skills\n    - extra/one\n";
    assert_eq!(
        run_skills_dirs(Some(original), &[".claude/skills".to_string()]).as_deref(),
        Some("skills:\n  dirs:\n    - .claude/skills\n"),
    );
}

#[test]
fn rejects_control_character_in_chosen_skill() {
    let dir = TempDir::new().expect("temp dir");
    let err = crate::set_permissions(dir.path(), [("foo", chosen(&["guide\ninjected: true"]))])
        .expect_err("refuse the write");
    assert!(err.to_string().contains("control character"), "{err:#}");
}

#[test]
fn rejects_inline_block_in_set_global_skills_dirs() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&path, "{ skills: { dirs: [] } }\n").expect("seed manifest");
    let err = crate::set_global_skills_dirs(&path, &[".claude/skills".to_string()])
        .expect_err("refuse inline block");
    assert!(err.to_string().contains("inline"), "{err:#}");
}

#[test]
fn removes_dirs_entry_while_preserving_other_skills_settings() {
    let original = "skills:\n  other: value\n  dirs:\n    - .claude/skills\n";
    let out = run_skills_dirs(Some(original), &[]);
    assert_eq!(out.as_deref(), Some("skills:\n  other: value\n"));
}

#[test]
fn upserts_dirs_into_existing_skills_block_with_other_entries() {
    let original = "skills:\n  other: value\n";
    let out = run_skills_dirs(Some(original), &[".claude/skills".to_string()]);
    assert_eq!(out.as_deref(), Some("skills:\n  dirs:\n    - .claude/skills\n  other: value\n"));
}

/// Run `set_global_skills_dirs` against `original` (when `Some`) and return the
/// resulting file contents.
fn run_skills_dirs(original: Option<&str>, dirs: &[String]) -> Option<String> {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    if let Some(text) = original {
        fs::write(&path, text).expect("seed manifest");
    }
    crate::set_global_skills_dirs(&path, dirs).expect("update succeeds");
    fs::read_to_string(&path).ok()
}

#[test]
fn a_chosen_skill_name_with_flow_indicators_reads_back_as_one_name() {
    let name = "a, b] {c}";
    let out = run(None, &[("drizzle-kit", chosen(&[name]))]).expect("manifest written");
    let parsed: pnpm_config::WorkspaceSettings = serde_saphyr::from_str(&out).expect("valid YAML");
    assert_eq!(
        parsed.permissions.expect("permissions").rules()["drizzle-kit"].skills,
        Some(SkillsPermission::Chosen(vec![name.to_string()])),
        "{out}",
    );
}

#[test]
fn ends_an_unterminated_last_line_before_appending() {
    let out = run(Some("permissions:\n  esbuild:\n    build: true"), &[("sharp", build(false))]);
    assert_eq!(
        out.as_deref(),
        Some("permissions:\n  esbuild:\n    build: true\n  sharp:\n    build: false\n"),
    );
    let out = run(Some("allowBuilds:\n  esbuild: true"), &[("sharp", build(false))]);
    assert_eq!(
        out.as_deref(),
        Some("allowBuilds:\n  esbuild: true\npermissions:\n  sharp:\n    build: false\n"),
    );
}

#[test]
fn allow_builds_writes_go_to_an_existing_permissions_block() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&path, "allowBuilds:\n  sharp: true\npermissions:\n  sharp:\n    build: true\n")
        .expect("seed manifest");

    crate::set_allow_builds(dir.path(), [("sharp", false), ("esbuild", true)])
        .expect("update succeeds");

    assert_eq!(
        fs::read_to_string(&path).expect("read manifest"),
        "permissions:\n  esbuild:\n    build: true\n  sharp:\n    build: false\n",
    );
}

/// A package's multi-line flow `permissions` entry is refused, not shadowed by a
/// duplicate block-style key.
#[test]
fn a_flow_style_package_entry_refuses_the_write() {
    let original = "permissions:\n  sharp: {\n    build: true\n  }\n";
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&path, original).expect("seed manifest");

    let err = crate::set_allow_builds(dir.path(), [("sharp", false)]).unwrap_err();
    assert!(matches!(err, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    let err = crate::set_permissions(dir.path(), [("sharp", build(false))]).unwrap_err();
    assert!(matches!(err, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    assert_eq!(fs::read_to_string(&path).expect("read manifest"), original);
}

#[test]
fn records_build_and_skill_permissions_inside_rules() {
    let original = "permissions:\n  rules: {}\n  unused: ignore\n";
    let updated =
        run(Some(original), &[("example", build(true)), ("example", all(false))]).unwrap();
    let parsed: serde_json::Value = serde_saphyr::from_str(&updated).unwrap();
    assert_eq!(
        parsed["permissions"],
        serde_json::json!({
            "rules": {"example": {"build": true, "skills": false}}, "unused": "ignore"
        }),
        "{updated}",
    );
}

#[test]
fn updates_boolean_word_permissions_under_rules() {
    for word in ["on", "off", "yes", "no", "y", "n", "true", "false"] {
        let original =
            format!("permissions:\n  unused: ignore\n  rules:\n    {word}:\n      build: false\n");
        let updated = run(Some(&original), &[(word, build(true))]).unwrap();
        assert_eq!(
            updated,
            format!("permissions:\n  unused: ignore\n  rules:\n    {word}:\n      build: true\n"),
        );

        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.yaml");
        let global_original = format!(
            "globalPackagesConfig:\n  permissions:\n    rules:\n      {word}:\n        build: false\n",
        );
        fs::write(&path, &global_original).unwrap();
        let mut entries = std::collections::BTreeMap::new();
        entries.insert(
            word.to_string(),
            pnpm_config::PackagePermissions {
                build: Some(pnpm_config::AllowBuild::Decided(true)),
                ..Default::default()
            },
        );
        crate::set_global_packages_permissions(&path, &entries).unwrap();
        let global_updated = fs::read_to_string(&path).unwrap();
        assert_eq!(
            global_updated,
            format!(
                "globalPackagesConfig:\n  permissions:\n    rules:\n      {word}:\n        build: true\n",
            ),
        );
    }
}
