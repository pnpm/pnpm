//! Up-front validation cases for the `remove` handler. Each case
//! errors before any install runs, exercising [`validate_removable`].

use super::{
    RemoveValidationError,
    edited_project_dirs,
    patterns::expand_remove_patterns,
    persist_selected_manifests,
    prepare_selected_manifests,
    validation::{
        validate_removable,
        validate_selected_remove,
    },
};
use crate::selected_project_indices;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::SilentReporter;
use pnpm_workspace::Project;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::{
    collections::HashSet,
    path::PathBuf,
};
use tempfile::TempDir;

#[expect(
    clippy::needless_pass_by_value,
    reason = "test helper called from multiple sites with owned literals; by-value keeps the call sites clean"
)]
fn manifest(value: serde_json::Value) -> (PackageManifest, TempDir) {
    let dir = tempfile::tempdir().expect("create tempdir");
    let path = dir.path().join("package.json");
    std::fs::write(&path, value.to_string()).expect("write package.json");
    (PackageManifest::from_path(path).expect("read package.json"), dir)
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter()
        .map(std::string::ToString::to_string)
        .collect()
}

fn expect_missing(
    manifest: &PackageManifest,
    names: &[&str],
    save_type: Option<DependencyGroup>,
) -> (String, Option<String>) {
    match validate_removable(manifest, &strings(names), save_type) {
        Err(RemoveValidationError::CannotRemoveMissingDeps { message, hint }) => (message, hint),
        other => panic!("expected CannotRemoveMissingDeps, got {other:?}"),
    }
}

#[test]
fn remove_should_fail_if_no_dependency_is_specified() {
    let (manifest, _dir) = manifest(json!({ "name": "x", "version": "1.0.0" }));
    let err = validate_removable(&manifest, &[], None).expect_err("empty removal must fail");
    assert!(matches!(err, RemoveValidationError::MustRemoveSomething), "got {err:?}");
    assert_eq!(err.to_string(), "At least one dependency name should be specified for removal");
}

#[test]
fn remove_should_fail_if_the_project_has_no_dependencies_at_all() {
    let (manifest, _dir) = manifest(json!({ "name": "x", "version": "1.0.0" }));

    assert_eq!(
        expect_missing(&manifest, &["express"], None),
        ("Cannot remove 'express': project has no dependencies of any kind".to_string(), None),
    );
    assert_eq!(
        expect_missing(&manifest, &["express"], Some(DependencyGroup::Prod)),
        ("Cannot remove 'express': project has no 'dependencies'".to_string(), None),
    );
    assert_eq!(
        expect_missing(&manifest, &["express"], Some(DependencyGroup::Dev)),
        ("Cannot remove 'express': project has no 'devDependencies'".to_string(), None),
    );
    assert_eq!(
        expect_missing(&manifest, &["express"], Some(DependencyGroup::Optional)),
        ("Cannot remove 'express': project has no 'optionalDependencies'".to_string(), None),
    );
}

#[test]
fn remove_should_fail_if_the_project_does_not_have_one_of_the_removed_dependencies() {
    let (manifest, _dir) = manifest(json!({
        "dependencies": { "prod-dep-1": "1.0.0", "prod-dep-2": "1.0.0" },
        "devDependencies": { "dev-dep-1": "1.0.0", "dev-dep-2": "1.0.0" },
        "optionalDependencies": { "optional-dep-1": "1.0.0", "optional-dep-2": "1.0.0" },
    }));
    let names = ["prod-dep-1", "dev-dep-1", "optional-dep-1"];

    assert_eq!(
        expect_missing(&manifest, &names, Some(DependencyGroup::Prod)),
        (
            "Cannot remove 'dev-dep-1', 'optional-dep-1': no such dependencies found in 'dependencies'".to_string(),
            Some("Available dependencies: prod-dep-1, prod-dep-2".to_string()),
        ),
    );
    assert_eq!(
        expect_missing(&manifest, &names, Some(DependencyGroup::Dev)),
        (
            "Cannot remove 'prod-dep-1', 'optional-dep-1': no such dependencies found in 'devDependencies'".to_string(),
            Some("Available dependencies: dev-dep-1, dev-dep-2".to_string()),
        ),
    );
    assert_eq!(
        expect_missing(&manifest, &names, Some(DependencyGroup::Optional)),
        (
            "Cannot remove 'prod-dep-1', 'dev-dep-1': no such dependencies found in 'optionalDependencies'".to_string(),
            Some("Available dependencies: optional-dep-1, optional-dep-2".to_string()),
        ),
    );

    assert_eq!(
        expect_missing(&manifest, &["express", "prod-dep-1", "dev-dep-1", "optional-dep-1"], None),
        (
            "Cannot remove 'express': no such dependency found".to_string(),
            Some(
                "Available dependencies: dev-dep-1, dev-dep-2, prod-dep-1, prod-dep-2, optional-dep-1, optional-dep-2"
                    .to_string(),
            ),
        ),
    );
}

#[test]
fn validate_removable_accepts_present_dependencies() {
    let (manifest, _dir) = manifest(json!({
        "dependencies": { "foo": "1.0.0" },
        "devDependencies": { "bar": "1.0.0" },
    }));
    validate_removable(&manifest, &strings(&["foo", "bar"]), None).expect("both names present");
    validate_removable(&manifest, &strings(&["bar"]), Some(DependencyGroup::Dev))
        .expect("bar present in devDependencies");
}

#[test]
fn selected_remove_prepares_and_persists_only_selected_projects() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let mut projects = ["a", "b", "c"]
        .into_iter()
        .map(|name| project_with_dependencies(dir.path(), name, &["foo", "keep"]))
        .collect::<Vec<_>>();
    let ordered_dirs = [projects[1].root_dir.clone(), projects[0].root_dir.clone()];
    let selected_dirs = ordered_dirs
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    let indices = selected_project_indices(&projects, &ordered_dirs, &selected_dirs);

    validate_selected_remove(&projects, &indices, &strings(&["foo"]), None)
        .expect("every selected manifest contains foo");
    prepare_selected_manifests::<SilentReporter>(&mut projects, &indices, &strings(&["foo"]), None);
    persist_selected_manifests::<SilentReporter>(&mut projects, &indices)
        .expect("persist selected manifests");

    assert_eq!(dependency_names(&projects[0].manifest), ["keep"]);
    assert_eq!(dependency_names(&projects[1].manifest), ["keep"]);
    assert_eq!(dependency_names(&projects[2].manifest), ["foo", "keep"]);
    assert_eq!(saved_dependency_names(&projects[0].manifest), ["keep"]);
    assert_eq!(saved_dependency_names(&projects[1].manifest), ["keep"]);
    assert_eq!(saved_dependency_names(&projects[2].manifest), ["foo", "keep"]);
}

#[test]
fn selected_remove_ignores_projects_without_the_requested_dependency() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let mut projects = vec![
        project_with_dependencies(dir.path(), "a", &["foo"]),
        project_with_dependencies(dir.path(), "b", &["bar"]),
    ];
    let ordered_dirs = projects
        .iter()
        .map(|project| project.root_dir.clone())
        .collect::<Vec<_>>();
    let selected_dirs = ordered_dirs
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    let indices = selected_project_indices(&projects, &ordered_dirs, &selected_dirs);

    validate_selected_remove(&projects, &indices, &strings(&["foo"]), None)
        .expect(
            "missing dependencies are ignored in recursive remove when at least one project has it",
        );
    prepare_selected_manifests::<SilentReporter>(&mut projects, &indices, &strings(&["foo"]), None);

    assert_eq!(dependency_names(&projects[0].manifest), Vec::<String>::new());
    assert_eq!(dependency_names(&projects[1].manifest), ["bar"]);
}

#[test]
fn selected_remove_fails_when_package_is_not_in_any_workspace_dependency() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let projects = vec![
        project_with_dependencies(dir.path(), "a", &["foo"]),
        project_with_dependencies(dir.path(), "b", &["bar"]),
    ];
    let ordered_dirs = projects
        .iter()
        .map(|project| project.root_dir.clone())
        .collect::<Vec<_>>();
    let selected_dirs = ordered_dirs
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    let indices = selected_project_indices(&projects, &ordered_dirs, &selected_dirs);

    let err = validate_selected_remove(&projects, &indices, &strings(&["baz"]), None)
        .expect_err("non-existent workspace dependency must fail");
    assert_eq!(err.to_string(), "Cannot remove 'baz': no such dependency found");
}

#[test]
fn selected_remove_still_requires_a_dependency_name() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let projects = vec![project_with_dependencies(dir.path(), "a", &["foo"])];
    let indices = vec![0];
    let error = validate_selected_remove(&projects, &indices, &[], None)
        .expect_err("empty recursive removal must fail");
    assert!(matches!(error, RemoveValidationError::MustRemoveSomething));
}

#[test]
fn remove_expands_dependency_glob_patterns() {
    let (manifest, _dir) = manifest(json!({
        "dependencies": {
            "@eslint/js": "1.0.0",
            "eslint": "1.0.0",
            "eslint-plugin-import": "1.0.0",
            "vite": "1.0.0"
        },
    }));

    assert_eq!(
        expand_remove_patterns(
            &manifest.available_dependency_names(None),
            &strings(&["eslint", "eslint-*"])
        ),
        strings(&["eslint", "eslint-plugin-import"]),
    );
}

#[test]
fn remove_preserves_missing_exact_dependencies_when_expanding_patterns() {
    let (manifest, _dir) = manifest(json!({
        "dependencies": {
            "eslint": "1.0.0",
            "eslint-plugin-import": "1.0.0"
        },
    }));

    let package_names = expand_remove_patterns(
        &manifest.available_dependency_names(None),
        &strings(&["left-pad", "eslint-*"]),
    );

    assert_eq!(package_names, strings(&["left-pad", "eslint-plugin-import"]));
    assert!(matches!(
        validate_removable(&manifest, &package_names, None),
        Err(RemoveValidationError::CannotRemoveMissingDeps { .. })
    ));
}

#[test]
fn remove_with_only_negated_dependency_patterns_is_a_no_op() {
    let (manifest, _dir) = manifest(json!({
        "dependencies": {
            "eslint": "1.0.0",
            "is-positive": "1.0.0"
        },
    }));

    assert_eq!(
        expand_remove_patterns(
            &manifest.available_dependency_names(None),
            &strings(&["!does-not-exist"])
        ),
        Vec::<String>::new(),
    );
}

#[test]
fn remove_exclusion_overrides_exact_dependency_name() {
    let available = strings(&["eslint", "eslint-plugin-import"]);

    assert_eq!(
        expand_remove_patterns(&available, &strings(&["eslint", "eslint-*", "!eslint"])),
        strings(&["eslint-plugin-import"]),
    );
}

#[test]
fn remove_exclusion_drops_exact_name_missing_from_save_field() {
    let available = strings(&["eslint-plugin-import"]);

    assert_eq!(
        expand_remove_patterns(&available, &strings(&["eslint", "eslint-*", "!eslint"])),
        strings(&["eslint-plugin-import"]),
    );
}

#[test]
fn selected_remove_skips_validation_of_excluded_exact_names() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let projects = vec![project_with_dependencies(dir.path(), "a", &["eslint-plugin-import"])];
    let package_names = strings(&["eslint", "eslint-*", "!eslint"]);

    assert!(validate_selected_remove(&projects, &[0], &package_names, None).is_ok());
}

#[test]
fn selected_remove_glob_matches_peer_only_dependencies() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let root_dir = dir.path().join("a");
    std::fs::create_dir_all(&root_dir).expect("create project directory");
    let package_json = root_dir.join("package.json");
    std::fs::write(
        &package_json,
        json!({ "name": "a", "peerDependencies": { "eslint-config-example": "1.0.0" } }).to_string(
        ),
    )
    .expect("write package.json");
    let mut projects = vec![Project {
        root_dir,
        manifest: PackageManifest::from_path(package_json).expect("read package.json"),
        dependency_manifest: None,
    }];
    let indices = [0];
    let package_names = strings(&["eslint-*"]);

    assert!(validate_selected_remove(&projects, &indices, &package_names, None).is_ok());
    assert_eq!(edited_project_dirs(&projects, &indices, &package_names, None).len(), 1);
    prepare_selected_manifests::<SilentReporter>(&mut projects, &indices, &package_names, None);
    assert_eq!(
        projects[0].manifest
            .dependencies([DependencyGroup::Peer])
            .count(),
        0,
    );
}

#[test]
fn selected_remove_accepts_dependency_glob_patterns() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let projects = vec![
        project_with_dependencies(dir.path(), "a", &["eslint", "eslint-plugin-import"]),
        project_with_dependencies(dir.path(), "b", &["vite"]),
    ];
    let ordered_dirs = projects
        .iter()
        .map(|project| project.root_dir.clone())
        .collect::<Vec<_>>();
    let selected_dirs = ordered_dirs
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    let indices = selected_project_indices(&projects, &ordered_dirs, &selected_dirs);

    assert!(validate_selected_remove(&projects, &indices, &strings(&["eslint-*"]), None).is_ok());
    let edited = edited_project_dirs(&projects, &indices, &strings(&["eslint-*"]), None);
    assert_eq!(edited.len(), 1);
    assert!(edited.contains(&projects[0].root_dir));
}

#[test]
fn selected_remove_fails_when_mixed_exact_dependency_is_missing() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let projects = vec![project_with_dependencies(dir.path(), "a", &["eslint-plugin-import"])];
    let ordered_dirs = projects
        .iter()
        .map(|project| project.root_dir.clone())
        .collect::<Vec<_>>();
    let selected_dirs = ordered_dirs
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    let indices = selected_project_indices(&projects, &ordered_dirs, &selected_dirs);

    let err =
        validate_selected_remove(&projects, &indices, &strings(&["left-pad", "eslint-*"]), None)
            .expect_err("missing exact dependency must fail");
    assert_eq!(err.to_string(), "Cannot remove 'left-pad': no such dependency found");
}

#[test]
fn selected_remove_with_unmatched_glob_patterns_is_a_no_op() {
    let dir = tempfile::tempdir().expect("create tempdir");
    let projects = vec![project_with_dependencies(dir.path(), "a", &["foo"])];
    let ordered_dirs = projects
        .iter()
        .map(|project| project.root_dir.clone())
        .collect::<Vec<_>>();
    let selected_dirs = ordered_dirs
        .iter()
        .cloned()
        .collect::<HashSet<_>>();
    let indices = selected_project_indices(&projects, &ordered_dirs, &selected_dirs);

    assert!(
        validate_selected_remove(&projects, &indices, &strings(&["does-not-match-*"]), None)
            .is_ok(),
    );
    let edited = edited_project_dirs(&projects, &indices, &strings(&["does-not-match-*"]), None);
    assert!(edited.is_empty());
}

fn project_with_dependencies(root: &std::path::Path, name: &str, dependencies: &[&str]) -> Project {
    let root_dir = root.join(name);
    std::fs::create_dir_all(&root_dir).expect("create project directory");
    let package_json = root_dir.join("package.json");
    let dependencies = dependencies
        .iter()
        .map(|dependency| ((*dependency).to_string(), json!("1.0.0")))
        .collect::<serde_json::Map<_, _>>();
    std::fs::write(
        &package_json,
        json!({ "name": name, "dependencies": dependencies }).to_string(),
    )
    .expect("write package.json");
    Project {
        root_dir,
        manifest: PackageManifest::from_path(package_json).expect("read package.json"),
        dependency_manifest: None,
    }
}

fn dependency_names(manifest: &PackageManifest) -> Vec<String> {
    manifest.available_dependency_names(Some(DependencyGroup::Prod))
}

fn saved_dependency_names(manifest: &PackageManifest) -> Vec<String> {
    dependency_names(&PackageManifest::from_path(PathBuf::from(manifest.path())).expect("reread"))
}
