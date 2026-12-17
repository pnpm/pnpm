use super::{
    find_project_names,
    make_project,
    make_yaml_project,
};
use crate::{
    FindWorkspaceProjectsError,
    FindWorkspaceProjectsOpts,
    find_workspace_projects,
};
use pretty_assertions::assert_eq;
use std::fs;
use tempfile::TempDir;

#[test]
fn normalizes_literal_and_glob_patterns() {
    let tmp = TempDir::new().unwrap();
    make_project(tmp.path(), ".", "root");
    make_project(tmp.path(), "packages/alpha", "alpha");
    make_yaml_project(tmp.path(), "packages/beta", "beta");
    make_project(tmp.path(), "packages/.hidden", "hidden");
    make_project(tmp.path(), "projects/foo/bar/baz", "nested");

    for pattern in [
        "./packages/alpha",
        "././packages/alpha/",
        "./packages/./alpha",
        "packages/./alpha",
        "packages/alpha/.",
        "packages//alpha",
        ".//packages/alpha",
        "packages/missing/../alpha",
    ] {
        assert_eq!(
            find_project_names(tmp.path(), &[pattern]),
            vec!["root", "alpha"],
            "pattern: {pattern}",
        );
    }
    for pattern in [
        "./packages/*",
        "././packages/*",
        "./packages/**",
        "./packages/{alpha,beta}",
        "packages//./*",
        "packages/missing/../*",
    ] {
        assert_eq!(
            find_project_names(tmp.path(), &[pattern]),
            vec!["root", "alpha", "beta"],
            "pattern: {pattern}",
        );
    }
    assert_eq!(find_project_names(tmp.path(), &["./packages/.hidden"]), vec!["root", "hidden"]);
    assert_eq!(find_project_names(tmp.path(), &["./projects/foo/bar/baz"]), vec!["root", "nested"]);
    assert_eq!(find_project_names(tmp.path(), &["././", "packages/../"]), vec!["root"]);
    assert_eq!(
        find_project_names(tmp.path(), &["packages/alpha", "./packages/./alpha"]),
        vec!["root", "alpha"],
    );
}

#[test]
fn normalizes_negations_for_specialized_and_generic_patterns() {
    let tmp = TempDir::new().unwrap();
    make_project(tmp.path(), ".", "root");
    make_project(tmp.path(), "packages/alpha", "alpha");
    make_yaml_project(tmp.path(), "packages/beta", "beta");

    for include in ["packages/*", "./packages/**"] {
        for exclude in [
            "!./packages/alpha",
            "!././packages/alpha/",
            "!packages/./alpha",
            "!./packages//alpha",
            "!packages/missing/../alpha",
        ] {
            assert_eq!(
                find_project_names(tmp.path(), &[include, exclude]),
                vec!["root", "beta"],
                "patterns: {include}, {exclude}",
            );
        }
    }
}

#[test]
fn normalizes_patterns_above_the_workspace_root() {
    let tmp = TempDir::new().unwrap();
    make_project(tmp.path(), "workspace", "root");
    make_project(tmp.path(), "shared/alpha", "alpha");
    make_project(tmp.path(), "shared/beta", "beta");
    let workspace = tmp.path().join("workspace");

    for pattern in ["./../shared/*", "././../shared/*", "../shared/missing/../*"] {
        assert_eq!(
            find_project_names(&workspace, &[pattern, "!./../shared/./alpha"]),
            vec!["beta", "root"],
            "pattern: {pattern}",
        );
    }
}

#[test]
fn invalid_normalized_globs_report_the_original_pattern() {
    let tmp = TempDir::new().unwrap();
    for source in ["./packages//[", "!./packages//["] {
        let result = find_workspace_projects(
            tmp.path(),
            &FindWorkspaceProjectsOpts {
                patterns: Some(vec![source.to_string()]),
                ..Default::default()
            },
        );
        let Err(FindWorkspaceProjectsError::InvalidGlob { pattern, .. }) = result else {
            panic!("expected an invalid glob for {source}");
        };
        assert_eq!(pattern, source);
    }
}

/// A `packages:` pattern's `/` separators survive the join onto a Windows
/// workspace root, so a discovered project directory would mix them into
/// the root's `\` spelling, which the engine warning then prints verbatim.
#[cfg_attr(not(windows), ignore = "checks Windows path separators")]
#[test]
fn specialized_patterns_spell_project_roots_with_native_separators() {
    let tmp = TempDir::new().unwrap();
    make_project(tmp.path(), "packages/alpha", "alpha");
    make_project(tmp.path(), "group/packages/beta", "beta");

    for (pattern, expected_segments) in [
        ("packages/alpha", ["packages", "alpha"].as_slice()),
        ("group/packages/*", ["group", "packages", "beta"].as_slice()),
    ] {
        let projects = find_workspace_projects(
            tmp.path(),
            &FindWorkspaceProjectsOpts {
                patterns: Some(vec![pattern.to_string()]),
                ..Default::default()
            },
        )
        .unwrap();
        // The expected root is built component by component, so on Windows
        // it is natively spelled. Compare OsStr spellings, not paths: Path
        // equality compares components, which treats `/` and `\` as
        // equivalent and would accept mixed separators.
        let expected_root = expected_segments
            .iter()
            .fold(tmp.path().to_path_buf(), |root, segment| root.join(segment));
        let discovered: Vec<_> = projects
            .iter()
            .map(|project| project.root_dir.as_os_str())
            .collect();
        assert_eq!(discovered, vec![expected_root.as_os_str()], "pattern: {pattern}");
    }
}

#[test]
fn a_root_with_parent_components_discovers_each_project_once() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir_all(tmp.path().join("detour")).unwrap();
    make_project(tmp.path(), "workspace/packages/alpha", "alpha");
    let root = tmp.path().join("detour/../workspace");

    assert_eq!(find_project_names(&root, &["packages/alpha", "packages/**"]), vec!["alpha"],);
}

#[test]
fn negations_that_normalize_to_the_workspace_root_are_dropped() {
    let tmp = TempDir::new().unwrap();
    make_project(tmp.path(), ".", "root");
    make_project(tmp.path(), "packages/alpha", "alpha");

    for exclude in ["!.", "!./", "!packages/.."] {
        assert_eq!(
            find_project_names(tmp.path(), &["packages/*", exclude]),
            vec!["root", "alpha"],
            "exclude: {exclude}",
        );
    }
}
