use super::agent_skills_dir_from_lookup;
use pretty_assertions::assert_eq;
use std::{
    ffi::OsString,
    fs,
};

#[test]
fn detects_claude_code() {
    assert_eq!(
        agent_skills_dir_from_lookup(|var| (var == "CLAUDECODE").then(|| OsString::from("1"))),
        Some(".claude/skills"),
    );
    assert_eq!(
        agent_skills_dir_from_lookup(|var| (var == "CLAUDE_CODE").then(|| OsString::from("1"))),
        Some(".claude/skills"),
    );
}

#[test]
fn detects_cursor() {
    assert_eq!(
        agent_skills_dir_from_lookup(|var| (var == "CURSOR_AGENT").then(|| OsString::from("1"))),
        Some(".cursor/skills"),
    );
}

#[test]
fn detects_gemini_cli() {
    assert_eq!(
        agent_skills_dir_from_lookup(|var| (var == "GEMINI_CLI").then(|| OsString::from("1"))),
        Some(".gemini/skills"),
    );
}

#[test]
fn detects_antigravity() {
    assert_eq!(
        agent_skills_dir_from_lookup(|var| {
            (var == "ANTIGRAVITY_AGENT").then(|| OsString::from("1"))
        }),
        Some(".agents/skills"),
    );
}

#[test]
fn detects_copilot() {
    assert_eq!(
        agent_skills_dir_from_lookup(|var| (var == "COPILOT_AGENT").then(|| OsString::from("1"))),
        Some(".github/skills"),
    );
    assert_eq!(
        agent_skills_dir_from_lookup(|var| (var == "COPILOT_CLI").then(|| OsString::from("1"))),
        Some(".github/skills"),
    );
}

#[test]
fn detects_codex() {
    assert_eq!(
        agent_skills_dir_from_lookup(|var| {
            (var == "CODEX_THREAD_ID").then(|| OsString::from("xyz"))
        }),
        Some(".agents/skills"),
    );
    assert_eq!(
        agent_skills_dir_from_lookup(|var| (var == "CODEX_SANDBOX").then(|| OsString::from("1"))),
        Some(".agents/skills"),
    );
}

#[test]
fn detects_generic_ai_agent() {
    assert_eq!(
        agent_skills_dir_from_lookup(|var| (var == "AI_AGENT").then(|| OsString::from("1"))),
        Some(".agents/skills"),
    );
}

#[test]
fn ignores_empty_environment_variables() {
    assert_eq!(agent_skills_dir_from_lookup(|var| (var == "CLAUDECODE").then(OsString::new)), None);
}

#[test]
fn prefers_specific_agent_over_generic_fallback() {
    assert_eq!(
        agent_skills_dir_from_lookup(|var| {
            match var {
                "AI_AGENT" | "CURSOR_AGENT" => Some(OsString::from("1")),
                _ => None,
            }
        }),
        Some(".cursor/skills"),
    );
}

#[test]
fn returns_none_when_no_agent_variable_is_set() {
    assert_eq!(agent_skills_dir_from_lookup(|_| None), None);
}

#[test]
fn rejects_target_escaping_workspace_through_symlink() {
    let workspace = tempfile::tempdir().expect("create workspace tempdir");
    let external = tempfile::tempdir().expect("create external tempdir");

    pnpm_fs::symlink_dir(external.path(), &workspace.path().join(".agents"))
        .expect("symlink .agents to external directory");

    let targets = super::target_dirs(
        &pnpm_config::Config::default(),
        workspace.path(),
        Some(".agents/skills"),
        &[],
    )
    .expect("resolve targets");

    assert_eq!(targets, Vec::<std::path::PathBuf>::new());
    assert!(!external.path().join("skills").exists());
}

#[test]
fn rejects_configured_skills_dir_escaping_workspace() {
    let workspace = tempfile::tempdir().expect("create workspace tempdir");
    let config = pnpm_config::Config {
        skills_dirs: Some(vec!["../outside/skills".to_string()]),
        ..pnpm_config::Config::default()
    };

    let targets =
        super::target_dirs(&config, workspace.path(), None, &[]).expect("resolve targets");
    assert_eq!(targets, Vec::<std::path::PathBuf>::new());
}

#[test]
fn creates_and_returns_safe_target_inside_workspace() {
    let workspace = tempfile::tempdir().expect("create workspace tempdir");
    let expected = workspace.path().join(".agents/skills");

    let targets = super::target_dirs(
        &pnpm_config::Config::default(),
        workspace.path(),
        Some(".agents/skills"),
        &[],
    )
    .expect("resolve targets");

    assert_eq!(targets, vec![expected.clone()]);
    assert!(expected.is_dir());
}

// APFS rejects non-UTF-8 names when creating the fixture.
#[cfg(target_os = "linux")]
#[test]
fn rejects_an_alias_to_an_unrecordable_directory() {
    use std::{
        ffi::OsStr,
        os::unix::ffi::OsStrExt,
    };

    let workspace = tempfile::tempdir().unwrap();
    let dir = workspace
        .path()
        .join(OsStr::from_bytes(b"skills\xff"));
    fs::create_dir(&dir).unwrap();
    let alias = workspace.path().join("chosen");
    pnpm_fs::symlink_dir(&dir, &alias).unwrap();
    let config = pnpm_config::Config {
        skills_dirs: Some(vec!["chosen".to_string()]),
        ..pnpm_config::Config::default()
    };

    assert!(super::targets_changed(&config, workspace.path(), None, &[]));
    let (path, error) = super::target_dirs(&config, workspace.path(), None, &[]).unwrap_err();
    assert_eq!(path, alias);
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);

    let link = alias.join("guide");
    std::os::unix::fs::symlink("../node_modules/foo/skills/guide", &link).unwrap();
    crate::agent_skills::prune_agent_skill_links(
        workspace.path(),
        &["chosen/guide".to_string()],
        &std::collections::BTreeSet::new(),
    )
    .unwrap();
    assert!(fs::symlink_metadata(link).is_err());
}

#[test]
fn targets_changed_ignores_unrecordable_paths() {
    let workspace = tempfile::tempdir().unwrap();
    let config = pnpm_config::Config {
        skills_dirs: Some(vec!["agent/../skills".to_string()]),
        ..pnpm_config::Config::default()
    };
    assert!(!super::targets_changed(&config, workspace.path(), None, &[]));
}

#[test]
fn targets_changed_ignores_escaping_target() {
    let workspace = tempfile::tempdir().expect("create workspace tempdir");
    let external = tempfile::tempdir().expect("create external tempdir");

    pnpm_fs::symlink_dir(external.path(), &workspace.path().join(".agents"))
        .expect("symlink .agents to external directory");

    assert!(!super::targets_changed(
        &pnpm_config::Config::default(),
        workspace.path(),
        Some(".agents/skills"),
        &[],
    ));
}

#[test]
fn accepts_target_symlinked_inside_workspace() {
    let workspace = tempfile::tempdir().expect("create workspace tempdir");
    let internal = workspace.path().join("internal_agents");
    fs::create_dir(&internal).expect("create internal dir");

    pnpm_fs::symlink_dir(&internal, &workspace.path().join(".agents"))
        .expect("symlink .agents to internal directory");

    let targets = super::target_dirs(
        &pnpm_config::Config::default(),
        workspace.path(),
        Some(".agents/skills"),
        &[],
    )
    .expect("resolve targets");

    assert_eq!(targets, vec![internal.join("skills")]);
    assert!(internal.join("skills").is_dir());
}

#[test]
fn detected_agent_dirs_offers_standard_dirs_and_existing_directories() {
    let workspace = tempfile::tempdir().expect("create workspace tempdir");
    fs::create_dir_all(workspace.path().join(".custom-agent/skills")).expect("create custom dir");

    let detected = super::detected_agent_dirs(workspace.path());

    assert!(detected.contains(&".agent/skills".to_string()));
    assert!(detected.contains(&".agents/skills".to_string()));
    assert!(detected.contains(&".claude/skills".to_string()));
    assert!(detected.contains(&".cursor/skills".to_string()));
    assert!(detected.contains(&".custom-agent/skills".to_string()));
}

#[test]
fn detected_agent_dirs_includes_active_agent_target() {
    let workspace = tempfile::tempdir().expect("create workspace tempdir");
    let detected =
        super::detected_agent_dirs_with_agent(workspace.path(), Some(".custom-env-agent/skills"));
    assert!(detected.contains(&".custom-env-agent/skills".to_string()));
}
