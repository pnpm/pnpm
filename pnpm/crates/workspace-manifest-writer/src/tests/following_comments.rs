use super::{
    run_age_excludes,
    run_allow_builds,
    run_ignore_ghsas,
};
use crate::PermissionValue;
use std::{
    fs,
    path::Path,
};
use tempfile::TempDir;

/// Seed a manifest with `original`, run `edit` on its directory and path, and
/// return what the file holds afterward.
fn run_edit(original: &str, edit: impl FnOnce(&Path, &Path)) -> String {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join(crate::WORKSPACE_MANIFEST_FILENAME);
    fs::write(&path, original).expect("seed manifest");
    edit(dir.path(), &path);
    let out = fs::read_to_string(&path).expect("read manifest");
    eprintln!("{out}");
    out
}

#[test]
fn replacing_an_allow_builds_value_keeps_the_next_entry_comment() {
    let original = "allowBuilds:\n  esbuild: set this to true or false\n  # keep sharp blocked\n  sharp: false\n";
    assert_eq!(
        run_allow_builds(Some(original), &[("esbuild", true)]).as_deref(),
        Some("allowBuilds:\n  esbuild: true\n  # keep sharp blocked\n  sharp: false\n"),
    );
}

#[test]
fn replacing_the_last_allow_builds_value_keeps_the_next_section_comment() {
    let original = "allowBuilds:\n  esbuild: false\n\n# projects\npackages:\n  - '*'\n";
    assert_eq!(
        run_allow_builds(Some(original), &[("esbuild", true)]).as_deref(),
        Some("allowBuilds:\n  esbuild: true\n\n# projects\npackages:\n  - '*'\n"),
    );
}

#[test]
fn replacing_a_block_value_drops_only_the_lines_it_owns() {
    let original = "permissions:\n  foo:\n    skills:\n      # first\n      - a\n      # last\n    # about build\n    build: true\n";
    let out = run_edit(original, |dir, _| {
        let value = PermissionValue::Skills(pnpm_config::SkillsPermission::All(true));
        crate::set_permissions(dir, [("foo", value)]).expect("update succeeds");
    });
    assert_eq!(out, "permissions:\n  foo:\n    skills: true\n    # about build\n    build: true\n");
}

#[test]
fn moving_an_allow_builds_entry_takes_its_comment_and_keeps_the_next_one() {
    let original = "allowBuilds:\n  # about esbuild\n  esbuild: false\n  # about sharp\n  sharp: false\n\n# decisions\npermissions: {}\n";
    let out = run_edit(original, |dir, _| {
        crate::set_permissions(dir, [("esbuild", PermissionValue::Build(true))])
            .expect("update succeeds");
    });
    assert_eq!(
        out,
        "allowBuilds:\n  # about sharp\n  sharp: false\n\n# decisions\npermissions: { esbuild: { build: true } }\n",
    );
}

#[test]
fn moving_a_blank_separated_allow_builds_entry_leaves_one_separator() {
    let original =
        "allowBuilds:\n  a: false\n\n  b: false\n\n  # about c\n  c: false\n\npermissions: {}\n";
    let out = run_edit(original, |dir, _| {
        crate::set_permissions(dir, [("b", PermissionValue::Build(true))])
            .expect("update succeeds");
    });
    assert_eq!(
        out,
        "allowBuilds:\n  a: false\n\n  # about c\n  c: false\n\npermissions: { b: { build: true } }\n",
    );
}

#[test]
fn replacing_skills_dirs_keeps_the_following_comments() {
    let original = "skills:\n  dirs:\n    - old\n\n  # about other\n  other: value\n";
    let dirs = ["new".to_string()];
    let out = run_edit(original, |_, path| {
        crate::set_global_skills_dirs(path, &dirs).expect("update succeeds");
    });
    assert_eq!(out, "skills:\n  dirs:\n    - new\n\n  # about other\n  other: value\n");
}

#[test]
fn replacing_nested_skills_dirs_keeps_the_next_section_comment() {
    let original =
        "globalPackagesConfig:\n  skills:\n    dirs:\n      - old\n\n# store\nstoreDir: /store\n";
    let dirs = ["new".to_string()];
    let out = run_edit(original, |_, path| {
        crate::set_global_packages_skills_dirs(path, &dirs).expect("update succeeds");
    });
    assert_eq!(
        out,
        "globalPackagesConfig:\n  skills:\n    dirs: [\"new\"]\n\n# store\nstoreDir: /store\n",
    );
}

/// An empty list has no items whose lines could be reused, so the whole entry
/// is rendered again.
#[test]
fn filling_an_empty_list_keeps_the_following_comments() {
    assert_eq!(
        run_age_excludes(
            Some("agePolicy:\n  exclude:\n  # about minimum\n  minimum: 60\n"),
            &["foo"],
        )
        .as_deref(),
        Some("agePolicy:\n  exclude:\n    - foo\n  # about minimum\n  minimum: 60\n"),
    );
    assert_eq!(
        run_ignore_ghsas(
            Some("audit:\n  ignore:\n\n# projects\npackages:\n  - '*'\n"),
            &["GHSA-aaaa-bbbb-cccc"],
        )
        .as_deref(),
        Some("audit:\n  ignore:\n    - GHSA-aaaa-bbbb-cccc\n\n# projects\npackages:\n  - '*'\n"),
    );
}

#[test]
fn inserting_a_block_entry_keeps_the_following_comments_with_their_keys() {
    let original = "permissions:\n  foo:\n    skills: false\n\n  # about zoo\n  zoo:\n    skills: false\n\n# projects\npackages:\n  - '*'\n";
    let out = run_edit(original, |dir, _| {
        let allow = || PermissionValue::Skills(pnpm_config::SkillsPermission::All(true));
        crate::set_permissions(dir, [("foo", allow()), ("goo", allow()), ("zzz", allow())])
            .expect("update succeeds");
    });
    assert_eq!(
        out,
        "permissions:\n  foo:\n    skills: true\n  goo:\n    skills: true\n\n  # about zoo\n  zoo:\n    skills: false\n  zzz:\n    skills: true\n\n# projects\npackages:\n  - '*'\n",
    );
}
