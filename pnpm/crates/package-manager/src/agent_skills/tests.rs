use super::{
    AgentSkillsError,
    AgentSkillsState,
    SyncAgentSkills,
    sync_agent_skills,
};
use pnpm_config::{
    Config,
    SkillsPermission,
};
use pnpm_lockfile::Lockfile;
use pnpm_modules_yaml::IncludedDependencies;
use pretty_assertions::assert_eq;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
    },
    fmt::Write as _,
    fs,
    path::{
        Path,
        PathBuf,
    },
};
use tempfile::TempDir;

const ALL_GROUPS: IncludedDependencies = IncludedDependencies {
    dependencies: true,
    dev_dependencies: true,
    optional_dependencies: true,
};

/// A workspace whose root project depends on `deps` (`alias`, `version`,
/// skills shipped).
fn workspace(deps: &[(&str, &str, &[&str])]) -> (TempDir, Lockfile) {
    let root = tempfile::tempdir().expect("create workspace");
    let mut lockfile =
        String::from("lockfileVersion: '9.0'\nimporters:\n  .:\n    devDependencies:\n");
    for (alias, version, skills) in deps {
        writeln!(
            lockfile,
            "      '{alias}':\n        specifier: {version}\n        version: {version}",
        )
        .expect("write to a String");
        install_package(
            &root
                .path()
                .join("node_modules")
                .join(alias),
            skills,
        );
    }
    (root, serde_saphyr::from_str(&lockfile).expect("parse lockfile"))
}

fn install_package(dir: &Path, skills: &[&str]) {
    fs::create_dir_all(dir).expect("create package dir");
    for skill in skills {
        let skill_dir = dir.join("skills").join(skill);
        fs::create_dir_all(&skill_dir).expect("create skill dir");
        fs::write(skill_dir.join("SKILL.md"), "# skill\n").expect("write SKILL.md");
    }
}

fn config(allow_skills: &[(&str, bool)], skills_dirs: Option<&[&str]>) -> Config {
    config_decided(
        &allow_skills
            .iter()
            .map(|(pkg, allowed)| (pkg.to_string(), SkillsPermission::All(*allowed)))
            .collect::<Vec<_>>(),
        skills_dirs,
    )
}

fn config_decided(
    allow_skills: &[(String, SkillsPermission)],
    skills_dirs: Option<&[&str]>,
) -> Config {
    Config {
        allow_skills: allow_skills
            .iter()
            .cloned()
            .collect::<HashMap<_, _>>(),
        skills_dirs: skills_dirs.map(|dirs| {
            dirs.iter()
                .map(ToString::to_string)
                .collect()
        }),
        ..Config::default()
    }
}

fn sync(
    root: &Path,
    lockfile: &Lockfile,
    config: &Config,
    linked: &[String],
    agent_dir: Option<&str>,
) -> Result<AgentSkillsState, AgentSkillsError> {
    sync_agent_skills(&SyncAgentSkills {
        config,
        workspace_root: root,
        lockfile,
        included: ALL_GROUPS,
        linked,
        agent_dir,
        target_root: root,
        hoisted_locations: None,
    })
}

fn link_target(path: &Path) -> PathBuf {
    fs::canonicalize(path).expect("resolve link")
}

#[test]
fn skills_gitignore_false_removes_the_block_and_writes_no_other_gitignore() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let claude_ignore = root.path().join(".claude/skills/.gitignore");
    let cursor_ignore = root.path().join(".cursor/skills/.gitignore");
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    fs::create_dir_all(root.path().join(".cursor/skills")).unwrap();
    let own_rules = "pnpm-*\n!.gitignore";
    fs::write(&cursor_ignore, own_rules).unwrap();
    let listed = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();
    assert_eq!(fs::read_to_string(&claude_ignore).unwrap(), "# pnpm\n/guide\n# pnpm end\n");
    assert_eq!(
        fs::read_to_string(&cursor_ignore).unwrap(),
        "pnpm-*\n!.gitignore\n# pnpm\n/guide\n# pnpm end\n",
    );
    fs::write(&cursor_ignore, own_rules).unwrap();
    let unlisted =
        |approved| Config { skills_gitignore: Some(false), ..config(&[("foo", approved)], None) };

    let state = sync(root.path(), &lockfile, &unlisted(true), &listed.linked, None).unwrap();

    assert_eq!(state.linked, [".claude/skills/guide", ".cursor/skills/guide"]);
    assert!(!claude_ignore.exists());
    assert_eq!(fs::read_to_string(&cursor_ignore).unwrap(), own_rules);

    let state = sync(root.path(), &lockfile, &unlisted(false), &state.linked, None).unwrap();

    assert_eq!(state.linked, Vec::<String>::new());
    assert!(fs::symlink_metadata(root.path().join(".claude/skills/guide")).is_err());
    assert!(!claude_ignore.exists());
    assert_eq!(fs::read_to_string(&cursor_ignore).unwrap(), own_rules);
}

#[test]
fn skills_gitignore_false_removes_the_block_when_agent_skills_are_turned_off() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let gitignore = root.path().join(".claude/skills/.gitignore");
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    fs::write(&gitignore, "pnpm-*\r\nlocal").unwrap();
    let listed = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();
    fs::write(&gitignore, "pnpm-*\r\n# pnpm\n/guide\n# pnpm end\nlocal").unwrap();
    let off = Config { skills_gitignore: Some(false), ..config(&[("foo", true)], Some(&[])) };

    sync(root.path(), &lockfile, &off, &listed.linked, None).unwrap();

    assert_eq!(fs::read_to_string(&gitignore).unwrap(), "pnpm-*\r\nlocal");
}

#[test]
#[cfg_attr(not(unix), ignore = "requires the Unix mkfifo command")]
fn skills_gitignore_false_does_not_read_a_named_pipe() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let skills_dir = root.path().join(".claude/skills");
    fs::create_dir_all(&skills_dir).unwrap();
    let mut mkfifo = pnpm_process::Command::new("mkfifo");
    mkfifo.arg(skills_dir.join(".gitignore"));
    let fifo_status = mkfifo.status().expect("run mkfifo");
    assert!(fifo_status.success(), "mkfifo failed");
    let unlisted = Config { skills_gitignore: Some(false), ..config(&[("foo", true)], None) };

    let state = sync(root.path(), &lockfile, &unlisted, &[], None).unwrap();

    assert_eq!(state.linked, [".claude/skills/guide"]);
}

#[test]
fn skills_gitignore_false_refuses_an_unreadable_gitignore_before_changing_links() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let skills_dir = root.path().join(".claude/skills");
    fs::create_dir_all(&skills_dir).unwrap();
    let listed = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();
    fs::write(skills_dir.join(".gitignore"), [0xff, 0xfe]).unwrap();
    let revoked = Config { skills_gitignore: Some(false), ..config(&[("foo", false)], None) };

    let error = sync(root.path(), &lockfile, &revoked, &listed.linked, None).unwrap_err();

    assert!(matches!(error, AgentSkillsError::Io { .. }), "{error:?}");
    assert!(skills_dir.join("guide/SKILL.md").is_file());
}

#[test]
fn records_unapproved_skills_as_pending() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"]), ("bar", "1.0.0", &[])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();

    let state = sync(root.path(), &lockfile, &config(&[], None), &[], None).unwrap();

    assert_eq!(
        state,
        AgentSkillsState { pending: vec!["foo@1.0.0".to_string()], ..Default::default() },
    );
    assert_eq!(fs::read_dir(root.path().join(".claude/skills")).unwrap().count(), 0);
}

#[test]
fn links_approved_skills_into_existing_agent_dirs() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide", "migrate"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    fs::create_dir_all(root.path().join(".cursor/skills")).unwrap();
    fs::write(root.path().join(".claude/skills/.gitignore"), "local-*").unwrap();

    let state = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();

    assert_eq!(state.pending, Vec::<String>::new());
    assert_eq!(
        state.linked,
        [
            ".claude/skills/guide",
            ".claude/skills/migrate",
            ".cursor/skills/guide",
            ".cursor/skills/migrate",
        ],
    );
    assert_eq!(
        link_target(&root.path().join(".claude/skills/guide")),
        link_target(&root.path().join("node_modules/foo/skills/guide")),
    );
    assert_eq!(
        fs::read_to_string(root.path().join(".claude/skills/.gitignore")).unwrap(),
        "local-*\n# pnpm\n/guide\n/migrate\n# pnpm end\n",
    );
    assert_eq!(
        fs::read_to_string(root.path().join(".cursor/skills/.gitignore")).unwrap(),
        "# pnpm\n/guide\n/migrate\n# pnpm end\n",
    );
}

#[test]
fn chosen_skills_link_only_the_chosen_ones() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide", "migrate"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();

    let state = sync(
        root.path(),
        &lockfile,
        &config_decided(
            &[("foo".to_string(), SkillsPermission::Chosen(vec!["guide".to_string()]))],
            None,
        ),
        &[],
        None,
    )
    .unwrap();

    assert_eq!(state.pending, Vec::<String>::new());
    assert_eq!(state.linked, [".claude/skills/guide"]);
    assert!(
        !root
            .path()
            .join(".claude/skills/migrate")
            .exists(),
    );
}

#[test]
fn links_skills_nested_in_category_directories() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide", "engineering/implement"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();

    let state = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();

    assert_eq!(state.linked, [".claude/skills/guide", ".claude/skills/implement"]);
    assert_eq!(
        link_target(&root.path().join(".claude/skills/implement")),
        link_target(&root.path().join("node_modules/foo/skills/engineering/implement")),
    );
}

#[test]
fn a_skill_name_one_package_ships_twice_links_its_first_directory() {
    let (root, lockfile) =
        workspace(&[("foo", "1.0.0", &["engineering/implement", "productivity/implement"])]);
    let skills = root.path().join(".claude/skills");
    fs::create_dir_all(&skills).unwrap();

    let state = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();

    assert_eq!(state.linked, [".claude/skills/implement"]);
    assert!(
        fs::canonicalize(skills.join("implement"))
            .unwrap()
            .ends_with("skills/engineering/implement"),
    );
}

#[test]
fn creates_the_dir_of_the_agent_named_by_the_environment() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);

    let state =
        sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], Some(".claude/skills"))
            .unwrap();

    assert_eq!(state.linked, [".claude/skills/guide"]);
    assert!(
        root.path()
            .join(".claude/skills/guide/SKILL.md")
            .is_file(),
    );
}

#[cfg(unix)]
#[test]
fn links_through_a_symlinked_workspace_path() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    let aliases = tempfile::tempdir().expect("create alias dir");
    let alias = aliases.path().join("workspace");
    std::os::unix::fs::symlink(root.path(), &alias).unwrap();

    sync(&alias, &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();

    assert!(alias.join(".claude/skills/guide/SKILL.md").is_file());
}

#[test]
fn explicit_dirs_replace_detection() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();

    let state = sync(
        root.path(),
        &lockfile,
        &config(&[("foo", true)], Some(&["agents/skills"])),
        &[],
        Some(".gemini/skills"),
    )
    .unwrap();

    assert_eq!(state.linked, ["agents/skills/guide"]);
    assert!(!root.path().join(".gemini").exists());
}

#[test]
fn leaves_approved_skills_unlinked_without_a_dir() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);

    let state = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None)
        .expect("sync without a target directory");

    assert_eq!(state, AgentSkillsState { has_unlinked_skills: true, ..Default::default() });
}

#[test]
fn denied_skills_are_neither_pending_nor_linked() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();

    let state = sync(root.path(), &lockfile, &config(&[("foo", false)], None), &[], None).unwrap();

    assert_eq!(state, AgentSkillsState::default());
}

#[test]
fn prunes_entries_that_are_no_longer_approved() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills/hand-written")).unwrap();
    let linked =
        sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap().linked;
    assert!(
        root.path()
            .join(".claude/skills/guide")
            .exists(),
    );

    let state = sync(root.path(), &lockfile, &config(&[], None), &linked, None).unwrap();

    assert_eq!(state.pending, ["foo@1.0.0"]);
    assert!(
        !root
            .path()
            .join(".claude/skills/guide")
            .exists(),
    );
    assert!(
        root.path()
            .join(".claude/skills/hand-written")
            .exists(),
    );
}

#[test]
fn prunes_only_recorded_links() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let skills = root.path().join(".claude/skills");
    fs::create_dir_all(skills.join("pnpm-replaced")).unwrap();
    fs::create_dir_all(skills.join("hand-written")).unwrap();
    fs::create_dir_all(skills.join("taken")).unwrap();
    pnpm_fs::force_symlink_dir(
        &root.path().join("node_modules/foo/skills/guide"),
        &skills.join("stale"),
    )
    .unwrap();
    fs::create_dir_all(root.path().join("pnpm-outside")).unwrap();
    let recorded = [
        ".claude/skills/pnpm-replaced".to_string(),
        ".claude/skills/hand-written".to_string(),
        ".claude/skills/taken".to_string(),
        ".claude/skills/stale".to_string(),
        ".claude/skills/../../pnpm-outside".to_string(),
    ];

    sync(root.path(), &lockfile, &config(&[], None), &recorded, None).unwrap();

    assert!(skills.join("pnpm-replaced").exists());
    assert!(skills.join("hand-written").exists());
    assert!(skills.join("taken").exists());
    assert!(fs::symlink_metadata(skills.join("stale")).is_err());
    assert!(
        root.path()
            .join("pnpm-outside")
            .exists(),
    );
}

#[test]
fn an_empty_dirs_list_turns_skills_off() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    let linked =
        sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap().linked;

    let state =
        sync(root.path(), &lockfile, &config(&[("foo", true)], Some(&[])), &linked, None).unwrap();

    assert_eq!(state, AgentSkillsState::default());
    assert!(
        !root
            .path()
            .join(".claude/skills/guide")
            .exists(),
    );
}

#[test]
fn a_taken_bare_name_falls_back_to_the_prefixed_one() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let occupied = root.path().join(".claude/skills/guide");
    fs::create_dir_all(&occupied).unwrap();
    fs::write(occupied.join("SKILL.md"), "mine").unwrap();

    let state = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();

    assert_eq!(state.linked, [".claude/skills/pnpm-foo-guide"]);
    assert_eq!(fs::read_to_string(occupied.join("SKILL.md")).unwrap(), "mine");
    assert_eq!(
        fs::read_to_string(root.path().join(".claude/skills/.gitignore")).unwrap(),
        "# pnpm\n/pnpm-foo-guide\n# pnpm end\n",
    );
}

#[test]
fn a_prefixed_fallback_name_may_still_be_occupied() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let skills = root.path().join(".claude/skills");
    fs::create_dir_all(skills.join("guide")).unwrap();
    fs::create_dir_all(skills.join("pnpm-foo-guide")).unwrap();
    fs::write(skills.join("pnpm-foo-guide/SKILL.md"), "mine").unwrap();

    let error = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None)
        .expect_err("no entry name is left");

    assert!(matches!(error, AgentSkillsError::Occupied { .. }));
    assert_eq!(fs::read_to_string(skills.join("pnpm-foo-guide/SKILL.md")).unwrap(), "mine");
}

#[test]
fn skill_names_differing_in_case_take_the_prefixed_names() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["Guide"]), ("bar", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();

    let state =
        sync(root.path(), &lockfile, &config(&[("foo", true), ("bar", true)], None), &[], None)
            .unwrap();

    assert_eq!(state.linked, [".claude/skills/pnpm-bar-guide", ".claude/skills/pnpm-foo-Guide"]);
}

#[test]
fn a_skill_directory_cannot_be_its_own_link_destination() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let enabled = config(&[("foo", true)], Some(&["node_modules/foo/skills"]));
    let error = sync(root.path(), &lockfile, &enabled, &[], None).unwrap_err();
    assert!(error.to_string().contains("outside the package"), "{error}");
}

#[test]
fn rejects_a_destination_under_a_symlinked_source_before_creating_it() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let package = root.path().join("node_modules/foo");
    let source = package.join("shipped");
    fs::rename(package.join("skills"), &source).unwrap();
    pnpm_fs::symlink_dir(&source, &package.join("skills")).unwrap();
    let enabled = config(&[("foo", true)], Some(&["node_modules/foo/shipped/new"]));
    let error = sync(root.path(), &lockfile, &enabled, &[], None).unwrap_err();
    assert!(error.to_string().contains("outside the package"), "{error}");
    assert!(!source.join("new").exists());
}

#[test]
fn an_occupied_fallback_keeps_the_existing_links() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"]), ("bar", "1.0.0", &["guide"])]);
    let skills = root.path().join(".claude/skills");
    fs::create_dir_all(&skills).unwrap();
    let linked =
        sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap().linked;
    assert_eq!(linked, [".claude/skills/guide"]);
    fs::create_dir_all(skills.join("pnpm-bar-guide")).unwrap();

    let error =
        sync(root.path(), &lockfile, &config(&[("foo", true), ("bar", true)], None), &linked, None)
            .expect_err("the fallback name of bar is taken");

    assert!(matches!(error, AgentSkillsError::Occupied { .. }));
    assert!(skills.join("guide/SKILL.md").is_file());
}

#[cfg(unix)]
#[test]
fn preserves_an_unrecorded_dangling_link() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let skills = root.path().join(".claude/skills");
    fs::create_dir_all(&skills).unwrap();
    std::os::unix::fs::symlink(root.path().join("removed"), skills.join("guide")).unwrap();

    sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();

    assert_eq!(fs::read_link(skills.join("guide")).unwrap(), root.path().join("removed"));
    assert!(skills.join("pnpm-foo-guide/SKILL.md").is_file());
}

#[test]
fn disabled_skills_are_neither_pending_nor_linked() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    let config = Config { agent_skills_disabled: true, ..config(&[], None) };

    let state = sync(root.path(), &lockfile, &config, &[], None).unwrap();

    assert_eq!(state, AgentSkillsState::default());
}

#[cfg(unix)]
#[test]
fn ignores_a_skill_that_resolves_outside_its_package() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    let outside = root.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("SKILL.md"), "# outside\n").unwrap();
    std::os::unix::fs::symlink(&outside, root.path().join("node_modules/foo/skills/escape"))
        .unwrap();

    let state = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();

    assert_eq!(state.linked, [".claude/skills/guide"]);
}

/// A hoisted workspace whose `packages/b` depends on `foo@<version>`, with
/// `foo@1.0.0` shipping a skill in the root `node_modules`.
fn hoisted_workspace(version: &str) -> (TempDir, Lockfile) {
    let root = tempfile::tempdir().expect("create workspace");
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    fs::create_dir_all(root.path().join("packages/b")).unwrap();
    install_package(&root.path().join("node_modules/foo"), &["guide"]);
    let lockfile = serde_saphyr::from_str(&format!(
        "lockfileVersion: '9.0'\nimporters:\n  .: {{}}\n  packages/b:\n    dependencies:\n      foo:\n        specifier: {version}\n        version: {version}\n",
    ))
    .expect("parse lockfile");
    (root, lockfile)
}

fn sync_hoisted(
    root: &Path,
    lockfile: &Lockfile,
    allow_skills: &[(&str, bool)],
) -> AgentSkillsState {
    let locations =
        BTreeMap::from([("foo@1.0.0".to_string(), vec!["node_modules/foo".to_string()])]);
    let config =
        Config { node_linker: pnpm_config::NodeLinker::Hoisted, ..config(allow_skills, None) };
    sync_agent_skills(&SyncAgentSkills {
        config: &config,
        workspace_root: root,
        lockfile,
        included: ALL_GROUPS,
        linked: &[],
        agent_dir: None,
        target_root: root,
        hoisted_locations: Some(&locations),
    })
    .unwrap()
}

#[test]
fn finds_a_dependency_hoisted_to_the_workspace_root() {
    let (root, lockfile) = hoisted_workspace("1.0.0");

    let state = sync_hoisted(root.path(), &lockfile, &[]);

    assert_eq!(state.pending, ["foo@1.0.0"]);
}

/// `packages/b` depends on the `react@18` variant of `foo@1.0.0`. The
/// hoisted linker deduplicated it into the directory of the `react@17`
/// variant and recorded the directory under that variant's key.
#[test]
fn finds_a_dependency_recorded_under_another_peer_variant() {
    let (root, _) = hoisted_workspace("1.0.0");
    let lockfile: Lockfile = serde_saphyr::from_str(
        "lockfileVersion: '9.0'\nimporters:\n  .: {}\n  packages/b:\n    dependencies:\n      foo:\n        specifier: 1.0.0\n        version: 1.0.0(react@18.0.0)\n",
    )
    .expect("parse lockfile");
    let locations = BTreeMap::from([
        ("foo@1.0.0(react@17.0.0)".to_string(), vec!["node_modules/foo".to_string()]),
        ("foo@1.0.0-beta".to_string(), vec!["node_modules/other".to_string()]),
    ]);
    let config = Config { node_linker: pnpm_config::NodeLinker::Hoisted, ..config(&[], None) };

    let state = sync_agent_skills(&SyncAgentSkills {
        config: &config,
        workspace_root: root.path(),
        target_root: root.path(),
        lockfile: &lockfile,
        included: ALL_GROUPS,
        linked: &[],
        agent_dir: None,
        hoisted_locations: Some(&locations),
    })
    .unwrap();

    assert_eq!(state.pending, ["foo@1.0.0"]);
}

/// What is pending when `packages/b` depends on `foo@<version>` and the
/// root `node_modules/foo` is recorded under `recorded`.
fn pending_for(version: &str, recorded: &str) -> Vec<String> {
    let (root, _) = hoisted_workspace("1.0.0");
    let lockfile: Lockfile = serde_saphyr::from_str(&format!(
        "lockfileVersion: '9.0'\nimporters:\n  .: {{}}\n  packages/b:\n    dependencies:\n      foo:\n        specifier: 1.0.0\n        version: {version}\n",
    ))
    .expect("parse lockfile");
    let locations = BTreeMap::from([(recorded.to_string(), vec!["node_modules/foo".to_string()])]);
    let config = Config { node_linker: pnpm_config::NodeLinker::Hoisted, ..config(&[], None) };
    sync_agent_skills(&SyncAgentSkills {
        config: &config,
        workspace_root: root.path(),
        target_root: root.path(),
        lockfile: &lockfile,
        included: ALL_GROUPS,
        linked: &[],
        agent_dir: None,
        hoisted_locations: Some(&locations),
    })
    .unwrap()
    .pending
}

/// A directory recorded under another peer variant counts only when it
/// holds the same patch of the package version.
#[test]
fn a_directory_of_another_patch_is_not_the_dependency() {
    let patched = "1.0.0(patch_hash=aaaa)(react@18.0.0)";
    assert_eq!(pending_for(patched, "foo@1.0.0(patch_hash=aaaa)(react@17.0.0)").len(), 1);
    assert!(pending_for(patched, "foo@1.0.0(patch_hash=bbbb)(react@17.0.0)").is_empty());
    assert!(pending_for(patched, "foo@1.0.0(react@17.0.0)").is_empty());
    assert!(pending_for("1.0.0(react@18.0.0)", "foo@1.0.0(patch_hash=aaaa)").is_empty());
}

#[test]
fn a_custom_modules_dir_names_only_the_root_one() {
    let root = tempfile::tempdir().expect("create workspace");
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    install_package(&root.path().join("packages/b/node_modules/foo"), &["guide"]);
    let lockfile: Lockfile = serde_saphyr::from_str(
        "lockfileVersion: '9.0'\nimporters:\n  .: {}\n  packages/b:\n    dependencies:\n      foo:\n        specifier: 1.0.0\n        version: 1.0.0\n",
    )
    .expect("parse lockfile");
    let locations = BTreeMap::from([(
        "foo@1.0.0".to_string(),
        vec!["packages/b/node_modules/foo".to_string()],
    )]);
    let config = Config {
        node_linker: pnpm_config::NodeLinker::Hoisted,
        modules_dir: root.path().join("my_modules"),
        ..config(&[], None)
    };

    let state = sync_agent_skills(&SyncAgentSkills {
        config: &config,
        workspace_root: root.path(),
        lockfile: &lockfile,
        included: ALL_GROUPS,
        linked: &[],
        agent_dir: None,
        target_root: root.path(),
        hoisted_locations: Some(&locations),
    })
    .unwrap();

    assert_eq!(state.pending, ["foo@1.0.0"]);
}

#[test]
fn a_hoisted_copy_of_another_version_is_not_the_dependency() {
    let (root, lockfile) = hoisted_workspace("2.0.0");

    let state = sync_hoisted(root.path(), &lockfile, &[("foo@2.0.0", true)]);

    assert_eq!(state, AgentSkillsState::default());
}

#[test]
fn an_alias_that_leaves_node_modules_is_ignored() {
    let root = tempfile::tempdir().expect("create workspace");
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    fs::create_dir_all(root.path().join("node_modules")).unwrap();
    install_package(&root.path().join("outside"), &["guide"]);
    let lockfile: Lockfile = serde_saphyr::from_str(
        "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      '../outside':\n        specifier: 1.0.0\n        version: 1.0.0\n",
    )
    .expect("parse lockfile");

    let state = sync(root.path(), &lockfile, &config(&[], None), &[], None).unwrap();

    assert_eq!(state, AgentSkillsState::default());
}

#[test]
fn a_missing_higher_version_does_not_hide_an_installed_one() {
    let root = tempfile::tempdir().expect("create workspace");
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    install_package(&root.path().join("packages/b/node_modules/foo"), &["guide"]);
    let lockfile: Lockfile = serde_saphyr::from_str(
        "lockfileVersion: '9.0'\nimporters:\n  packages/a:\n    dependencies:\n      foo:\n        specifier: 2.0.0\n        version: 2.0.0\n  packages/b:\n    dependencies:\n      foo:\n        specifier: 1.0.0\n        version: 1.0.0\n",
    )
    .expect("parse lockfile");

    let state = sync(root.path(), &lockfile, &config(&[], None), &[], None).unwrap();

    assert_eq!(state.pending, ["foo@1.0.0"]);
}

#[test]
fn a_package_missing_from_one_importer_is_found_in_another() {
    let root = tempfile::tempdir().expect("create workspace");
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    install_package(&root.path().join("packages/b/node_modules/foo"), &["guide"]);
    let lockfile: Lockfile = serde_saphyr::from_str(
        "lockfileVersion: '9.0'\nimporters:\n  packages/a:\n    dependencies:\n      foo:\n        specifier: 1.0.0\n        version: 1.0.0\n  packages/b:\n    dependencies:\n      foo:\n        specifier: 1.0.0\n        version: 1.0.0\n",
    )
    .expect("parse lockfile");

    let state = sync(root.path(), &lockfile, &config(&[], None), &[], None).unwrap();

    assert_eq!(state.pending, ["foo@1.0.0"]);
}

#[test]
fn escapes_the_scope_of_a_package() {
    let (root, lockfile) = workspace(&[("@acme/kit", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills/guide")).unwrap();

    let state =
        sync(root.path(), &lockfile, &config(&[("@acme/kit", true)], None), &[], None).unwrap();

    assert_eq!(state.linked, [".claude/skills/pnpm-@acme+kit-guide"]);
}

#[test]
fn the_highest_version_decides() {
    let root = tempfile::tempdir().unwrap();
    let lockfile: Lockfile = serde_saphyr::from_str(concat!(
        "lockfileVersion: '9.0'\n",
        "importers:\n",
        "  .:\n",
        "    dependencies:\n",
        "      foo:\n",
        "        specifier: 1.0.0\n",
        "        version: 1.0.0\n",
        "  packages/app:\n",
        "    dependencies:\n",
        "      foo:\n",
        "        specifier: 2.0.0\n",
        "        version: 2.0.0\n",
    ))
    .unwrap();
    install_package(&root.path().join("node_modules/foo"), &["guide"]);
    install_package(&root.path().join("packages/app/node_modules/foo"), &[]);

    let state = sync(root.path(), &lockfile, &config(&[], None), &[], None).unwrap();

    assert_eq!(state, AgentSkillsState::default());
}

#[test]
fn records_the_resolved_skill_directory_for_cleanup() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let alias = root.path().join("selected");
    let original = root.path().join("original/skills");
    fs::create_dir_all(&original).unwrap();
    pnpm_fs::symlink_dir(&original, &alias).unwrap();
    let enabled = config(&[("foo", true)], Some(&["selected"]));
    let previous = ["selected/guide".to_string()];
    let state = sync(root.path(), &lockfile, &enabled, &previous, None).unwrap();
    assert_eq!(state.linked, ["original/skills/guide"]);
    let ignore = fs::read_to_string(original.join(".gitignore")).unwrap();
    assert!(ignore.contains("/guide"), "{ignore}");
    assert!(!super::targets::targets_changed(&enabled, root.path(), None, &state.linked));

    pnpm_fs::remove_symlink_dir(&alias).unwrap();
    fs::create_dir(&alias).unwrap();
    assert!(super::targets::targets_changed(&enabled, root.path(), None, &state.linked));
    sync(root.path(), &lockfile, &config(&[], Some(&[])), &state.linked, None).unwrap();
    assert!(!original.join("guide").exists());
}

#[cfg(unix)]
#[test]
fn records_literal_backslashes_in_unix_skill_directories() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let enabled = config(&[("foo", true)], Some(&[r"chosen\skills"]));
    let state = sync(root.path(), &lockfile, &enabled, &[], None).unwrap();
    assert_eq!(state.linked, [r"chosen\skills/guide"]);
    assert!(
        root.path()
            .join(r"chosen\skills/guide/SKILL.md")
            .is_file(),
    );
}

#[cfg(unix)]
#[test]
fn links_once_into_dirs_that_are_one_directory() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".agents/skills")).unwrap();
    fs::create_dir_all(root.path().join(".claude")).unwrap();
    std::os::unix::fs::symlink("../.agents/skills", root.path().join(".claude/skills")).unwrap();

    let state = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();

    assert_eq!(state.linked, [".agents/skills/guide"]);
}

#[cfg(unix)]
#[test]
fn skills_gitignore_false_does_not_write_through_a_symlinked_gitignore() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let target_dir = root.path().join(".claude/skills");
    fs::create_dir_all(&target_dir).unwrap();
    let external = tempfile::tempdir().expect("create external tempdir");
    let external_file = external.path().join("shared-gitignore");
    let shared_rules = "# pnpm\n/guide\n# pnpm end\n";
    fs::write(&external_file, shared_rules).unwrap();
    std::os::unix::fs::symlink(&external_file, target_dir.join(".gitignore")).unwrap();
    let unlisted = Config { skills_gitignore: Some(false), ..config(&[("foo", true)], None) };

    let state = sync(root.path(), &lockfile, &unlisted, &[], None).unwrap();

    assert_eq!(state.linked, [".claude/skills/guide"]);
    assert_eq!(fs::read_to_string(&external_file).unwrap(), shared_rules);
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_gitignore() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let target_dir = root.path().join(".claude/skills");
    fs::create_dir_all(&target_dir).unwrap();
    let external = tempfile::tempdir().expect("create external tempdir");
    let external_file = external.path().join("fake-gitignore");
    fs::write(&external_file, "").unwrap();
    std::os::unix::fs::symlink(&external_file, target_dir.join(".gitignore")).unwrap();

    let error =
        sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap_err();
    assert!(matches!(error, AgentSkillsError::Io { .. }));
    assert_eq!(fs::read_to_string(&external_file).unwrap(), "");
    assert!(
        fs::symlink_metadata(target_dir.join("guide")).is_err(),
        "no link is created that .modules.yaml would not record",
    );
}

#[test]
fn an_unreadable_gitignore_fails_before_linking() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let target_dir = root.path().join(".claude/skills");
    fs::create_dir_all(&target_dir).unwrap();
    fs::write(target_dir.join(".gitignore"), [0xff, 0xfe]).unwrap();

    let error =
        sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap_err();
    assert!(matches!(error, AgentSkillsError::Io { .. }));
    assert!(fs::symlink_metadata(target_dir.join("guide")).is_err());
}

#[cfg(unix)]
#[test]
fn a_failed_gitignore_write_removes_the_links_it_created() {
    use std::os::unix::fs::PermissionsExt;

    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let target_dir = root.path().join(".claude/skills");
    fs::create_dir_all(&target_dir).unwrap();
    let gitignore = target_dir.join(".gitignore");
    fs::write(&gitignore, "local\n").unwrap();
    fs::set_permissions(&gitignore, fs::Permissions::from_mode(0o444)).unwrap();
    if fs::OpenOptions::new()
        .append(true)
        .open(&gitignore)
        .is_ok()
    {
        // Running as root, which writes through the mode.
        return;
    }

    let error =
        sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap_err();
    assert!(matches!(error, AgentSkillsError::Io { .. }));
    assert!(fs::symlink_metadata(target_dir.join("guide")).is_err());
}

#[test]
fn peer_variants_choose_the_same_target_when_importers_change_order() {
    let root = tempfile::tempdir().unwrap();
    let variants = ["1.0.0(peer@1.0.0)", "1.0.0(peer@2.0.0)"];
    for variant in variants {
        install_package(
            &root
                .path()
                .join("node_modules/.pnpm")
                .join(variant)
                .join("foo"),
            &["guide"],
        );
    }
    let config = config(&[("foo", true)], Some(&[".claude/skills"]));
    let mut targets = Vec::new();
    let mut linked = Vec::new();
    for order in [variants, [variants[1], variants[0]]] {
        let mut yaml = String::from("lockfileVersion: '9.0'\nimporters:\n");
        for (importer, variant) in ["a", "b"].into_iter().zip(order) {
            let modules = root
                .path()
                .join(importer)
                .join("node_modules");
            fs::create_dir_all(&modules).unwrap();
            pnpm_fs::force_symlink_dir(
                &root
                    .path()
                    .join("node_modules/.pnpm")
                    .join(variant)
                    .join("foo"),
                &modules.join("foo"),
            )
            .unwrap();
            writeln!(yaml, "  {importer}:\n    dependencies:\n      foo:\n        specifier: 1.0.0\n        version: {variant}").unwrap();
        }
        let lockfile: Lockfile = serde_saphyr::from_str(&yaml).unwrap();
        let state = sync(root.path(), &lockfile, &config, &linked, None).unwrap();
        linked = state.linked;
        targets.push(link_target(&root.path().join(".claude/skills/guide")));
    }
    assert_eq!(targets[0], targets[1]);
}

/// A root project whose `foo` is `foo@1.0.0(peer@2.0.0)` in the virtual
/// store `node_modules/.pnpm`, with a config that names that store, and the
/// entry pnpm links for its skill named by `skill`, the bare skill name.
fn workspace_with_peer_variant(skill: &str) -> (TempDir, Lockfile, Config, String) {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("node_modules/.pnpm");
    let package = store.join("foo@1.0.0_peer@2.0.0/node_modules/foo");
    install_package(&package, &[skill]);
    pnpm_fs::force_symlink_dir(&package, &root.path().join("node_modules/foo")).unwrap();
    let yaml = "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      foo:\n        specifier: 1.0.0\n        version: 1.0.0(peer@2.0.0)\n";
    let mut config = config(&[("foo", true)], Some(&[".claude/skills"]));
    config.enable_global_virtual_store = false;
    config.install_state_dir = store;
    let entry = Path::new(skill)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    (root, serde_saphyr::from_str(yaml).unwrap(), config, entry)
}

#[test]
fn replaces_an_unrecorded_link_to_another_copy_in_the_virtual_store() {
    for old_slot in ["foo@1.0.0_peer@1.0.0", "foo@0.9.0"] {
        let (root, lockfile, config, entry) = workspace_with_peer_variant("guide");
        let old_skill = root
            .path()
            .join("node_modules/.pnpm")
            .join(old_slot)
            .join("node_modules/foo");
        install_package(&old_skill, &["guide"]);
        let link = root
            .path()
            .join(".claude/skills")
            .join(&entry);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        pnpm_fs::force_symlink_dir(&old_skill.join("skills/guide"), &link).unwrap();

        let state = sync(root.path(), &lockfile, &config, &[], None).unwrap();

        assert_eq!(state.linked, [format!(".claude/skills/{entry}")]);
        assert_eq!(
            link_target(&link),
            link_target(&root.path().join("node_modules/foo/skills/guide")),
        );
    }
}

#[test]
fn replaces_an_unrecorded_link_to_a_nested_skill_copy_in_the_virtual_store() {
    for old_slot in ["foo@1.0.0_peer@1.0.0", "foo@0.9.0"] {
        let (root, lockfile, config, entry) = workspace_with_peer_variant("engineering/implement");
        let old_skill = root
            .path()
            .join("node_modules/.pnpm")
            .join(old_slot)
            .join("node_modules/foo");
        install_package(&old_skill, &["engineering/implement"]);
        let link = root
            .path()
            .join(".claude/skills")
            .join(&entry);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        pnpm_fs::force_symlink_dir(&old_skill.join("skills/engineering/implement"), &link).unwrap();

        let state = sync(root.path(), &lockfile, &config, &[], None).unwrap();

        assert_eq!(state.linked, [format!(".claude/skills/{entry}")]);
        assert_eq!(
            link_target(&link),
            link_target(&root.path().join("node_modules/foo/skills/engineering/implement")),
        );
    }
}

#[test]
fn unrecorded_links_to_another_skill_or_outside_store_fall_back_to_the_prefixed_name() {
    for other in [
        "node_modules/.pnpm/bar@1.0.0/node_modules/bar/skills/guide",
        "node_modules/.pnpm/foo@1.0.0_peer@1.0.0/node_modules/foo/skills/migrate",
        "node_modules/.pnpm/foo@1.0.0_peer@1.0.0/node_modules/foo/skills/engineering/migrate",
        "copies/node_modules/foo/skills/guide",
    ] {
        let (root, lockfile, config, bare) = workspace_with_peer_variant("guide");
        let target = root.path().join(other);
        fs::create_dir_all(&target).unwrap();
        let link = root
            .path()
            .join(".claude/skills")
            .join(&bare);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        pnpm_fs::force_symlink_dir(&target, &link).unwrap();

        let state = sync(root.path(), &lockfile, &config, &[], None).unwrap();

        assert_eq!(state.linked, [".claude/skills/pnpm-foo-guide"], "{other}: {state:?}");
        assert_eq!(link_target(&link), link_target(&target));
    }
}

#[test]
fn cleanup_does_not_follow_a_recorded_directory_outside_the_workspace() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    let config = config(&[("foo", true)], None);
    let state = sync(root.path(), &lockfile, &config, &[], None).unwrap();
    let external = tempfile::tempdir().unwrap();
    let moved = external.path().join("claude");
    fs::rename(root.path().join(".claude"), &moved).unwrap();
    pnpm_fs::symlink_dir(&moved, &root.path().join(".claude")).unwrap();
    let ignore = moved.join("skills/.gitignore");
    let before = fs::read_to_string(&ignore).unwrap();

    let state = sync(root.path(), &lockfile, &config, &state.linked, None).unwrap();

    assert_eq!(state, AgentSkillsState { has_unlinked_skills: true, ..Default::default() });
    assert_eq!(fs::read_to_string(ignore).unwrap(), before);
    assert!(fs::symlink_metadata(moved.join("skills/guide")).is_ok());
}

#[test]
fn unused_approvals_do_not_invalidate_the_repeat_install() {
    for skills in [Vec::new(), vec!["guide"]] {
        let (root, _) = workspace(&[("foo", "1.0.0", &skills)]);
        let mut config = config(&[("foo", true)], Some(&[".claude/skills"]));
        config.modules_dir = root.path().join("node_modules");
        config.install_state_dir = root.path().to_path_buf();
        fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
        pnpm_modules_yaml::write_modules_manifest::<pnpm_modules_yaml::Host>(
            &config.modules_dir,
            pnpm_modules_yaml::Modules {
                included: ALL_GROUPS,
                has_unlinked_skills: (!skills.is_empty()).then_some(true),
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(super::agent_skill_targets_changed(&config, root.path()), !skills.is_empty());
    }
}

#[test]
fn duplicate_skill_names_link_once_a_target_appears() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"]), ("bar", "1.0.0", &["guide"])]);
    let config = config(&[("foo", true), ("bar", true)], None);
    let state = sync(root.path(), &lockfile, &config, &[], None).unwrap();
    assert_eq!(state, AgentSkillsState { has_unlinked_skills: true, ..Default::default() });

    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    let state = sync(root.path(), &lockfile, &config, &[], None).unwrap();
    assert_eq!(state.linked, [".claude/skills/pnpm-bar-guide", ".claude/skills/pnpm-foo-guide"]);
}

#[test]
fn two_packages_ship_the_same_skill_name_prefixes_both() {
    let (root, lockfile) = workspace(&[("a", "1.0.0", &["guide"]), ("b", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();

    let state = sync(root.path(), &lockfile, &config(&[("a", true), ("b", true)], None), &[], None)
        .unwrap();

    assert_eq!(state.linked, [".claude/skills/pnpm-a-guide", ".claude/skills/pnpm-b-guide"]);
    // Both prefixed entries resolve to their own package's skill.
    assert_eq!(
        link_target(&root.path().join(".claude/skills/pnpm-a-guide")),
        link_target(&root.path().join("node_modules/a/skills/guide")),
    );
    assert_eq!(
        link_target(&root.path().join(".claude/skills/pnpm-b-guide")),
        link_target(&root.path().join("node_modules/b/skills/guide")),
    );
}

#[test]
fn a_bare_name_taken_in_any_dir_is_prefixed_in_all_of_them() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    let cursor = root.path().join(".cursor/skills");
    fs::create_dir_all(&cursor).unwrap();
    fs::write(cursor.join("guide"), "an agent minding its own file\n").unwrap();

    let state = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();

    assert_eq!(state.linked, [".claude/skills/pnpm-foo-guide", ".cursor/skills/pnpm-foo-guide"]);
    assert_eq!(
        fs::read_to_string(cursor.join("guide")).unwrap(),
        "an agent minding its own file\n",
    );
}

#[test]
fn the_names_stay_across_syncs_of_the_same_state() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    fs::create_dir_all(root.path().join(".claude/skills")).unwrap();
    let first = sync(root.path(), &lockfile, &config(&[("foo", true)], None), &[], None).unwrap();

    let second =
        sync(root.path(), &lockfile, &config(&[("foo", true)], None), &first.linked, None).unwrap();

    assert_eq!(second, first);
}

#[test]
fn entries_prune_and_relink_when_the_naming_changes() {
    let (root, lockfile) = workspace(&[("foo", "1.0.0", &["guide"])]);
    let skills = root.path().join(".claude/skills");
    fs::create_dir_all(&skills).unwrap();
    // An entry that a pnpm which prefixed every name linked relinks under
    // the bare name.
    pnpm_fs::force_symlink_dir(
        &root.path().join("node_modules/foo/skills/guide"),
        &skills.join("pnpm-foo-guide"),
    )
    .unwrap();
    let linked = [".claude/skills/pnpm-foo-guide".to_string()];

    let state =
        sync(root.path(), &lockfile, &config(&[("foo", true)], None), &linked, None).unwrap();

    assert_eq!(state.linked, [".claude/skills/guide"]);
    assert!(fs::symlink_metadata(skills.join("pnpm-foo-guide")).is_err());
    assert!(skills.join("guide/SKILL.md").is_file());
}

#[test]
fn global_groups_keep_shared_links_and_each_others_ignore_rules() {
    let (root, lockfile) =
        workspace(&[("foo", "1.0.0", &["guide"]), ("bar", "1.0.0", &["reference"])]);
    let home = tempfile::tempdir().expect("create home");
    let dir = home.path().join(".claude/skills");
    let first_config = config(&[("foo", true)], Some(&[".claude/skills"]));
    let second_config = config(&[("foo", true), ("bar", true)], Some(&[".claude/skills"]));
    let sync = |config, other_links: &_| {
        super::sync_with_other_links(
            &SyncAgentSkills {
                config,
                workspace_root: root.path(),
                lockfile: &lockfile,
                included: ALL_GROUPS,
                linked: &[],
                agent_dir: None,
                target_root: home.path(),
                hoisted_locations: None,
            },
            other_links,
        )
        .expect("sync global skills")
    };
    let first = sync(&first_config, &BTreeSet::new());
    let second = sync(&second_config, &first.linked.iter().cloned().collect());
    let guide = dir.join("guide");
    let reference = dir.join("reference");
    let gitignore = dir.join(".gitignore");
    assert_eq!(second.linked, [".claude/skills/guide", ".claude/skills/reference"]);

    super::prune_agent_skill_links(
        home.path(),
        &first.linked,
        &second.linked.iter().cloned().collect(),
    )
    .expect("remove first group");
    assert!(guide.exists());
    assert!(reference.exists());
    let rules = fs::read_to_string(&gitignore).expect("read ignore rules");
    assert!(rules.contains("/guide\n") && rules.contains("/reference\n"), "{rules}");

    super::prune_agent_skill_links(home.path(), &second.linked, &BTreeSet::new())
        .expect("remove last group");
    assert!(guide.symlink_metadata().is_err());
    assert!(reference.symlink_metadata().is_err());
    assert!(!gitignore.exists());
}

#[cfg(unix)]
#[test]
fn a_global_sync_without_group_links_records_pending_skills_only() {
    let (root, lockfile) =
        workspace(&[("foo", "1.0.0", &["guide"]), ("bar", "1.0.0", &["reference"])]);
    let home = tempfile::tempdir().expect("create home");
    let dir = home.path().join(".claude/skills");
    fs::create_dir_all(&dir).expect("create the skills dir");
    let other_copy = tempfile::tempdir().expect("create another group's copy");
    std::os::unix::fs::symlink(other_copy.path(), dir.join("guide"))
        .expect("link another group's skill");
    fs::write(dir.join(".gitignore"), "# pnpm\n/guide\n").expect("write ignore rules");
    let config = Config {
        agent_skills_target_root: Some(home.path().to_path_buf()),
        ..config(&[("foo", true)], Some(&[".claude/skills"]))
    };
    let recorded = [".claude/skills/pnpm-foo-guide".to_string()];

    let state = super::sync_or_record_pending(
        &SyncAgentSkills {
            config: &config,
            workspace_root: root.path(),
            lockfile: &lockfile,
            included: ALL_GROUPS,
            linked: &recorded,
            agent_dir: None,
            target_root: home.path(),
            hoisted_locations: None,
        },
        &super::RecordedSkills { linked: &recorded, has_unlinked_skills: true },
    )
    .expect("sync");

    assert_eq!(
        state,
        AgentSkillsState {
            pending: vec!["bar@1.0.0".to_string()],
            linked: recorded.to_vec(),
            has_unlinked_skills: true,
        },
    );
    assert_eq!(fs::read_link(dir.join("guide")).expect("read link"), other_copy.path());
    assert_eq!(fs::read_to_string(dir.join(".gitignore")).expect("read"), "# pnpm\n/guide\n");
    assert!(fs::symlink_metadata(dir.join("pnpm-foo-guide")).is_err());
}
