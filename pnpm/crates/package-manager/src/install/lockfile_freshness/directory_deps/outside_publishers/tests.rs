use super::OutsidePublishers;
use crate::install::lockfile_freshness::DependencyManifestSources;
use pnpm_package_manifest::PackageManifest;
use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
};

fn project(dir: &str, publish_dir: &str) -> (PathBuf, PackageManifest) {
    let dir = PathBuf::from(dir);
    let manifest = PackageManifest::from_value(
        dir.join("package.json"),
        serde_json::json!({ "name": "pkg", "publishConfig": { "directory": publish_dir } }),
    );
    (dir, manifest)
}

/// The project that `recorded`, relative to `/ws`, is a copy of.
fn publisher_of(projects: &[(PathBuf, PackageManifest)], recorded: &str) -> Option<PathBuf> {
    let declared: Vec<_> = projects
        .iter()
        .map(|(dir, manifest)| (dir.clone(), manifest))
        .collect();
    let sources =
        DependencyManifestSources { declared: &declared, injected: None, workspace_projects: None };
    let dir = pnpm_fs::lexical_normalize(&Path::new("/ws").join(recorded));
    OutsidePublishers::index(&sources, Path::new("/ws"))
        .of_copy(&dir, recorded)
        .map(|publisher| publisher.project_dir.clone())
}

#[test]
fn a_copy_belongs_to_the_project_whose_recorded_path_it_has() {
    let projects = [
        project("/ws/a", "../lib"),
        project("/ws/b", "build/../../lib"),
        project("/ws/c", "dist/../out"),
        project("/ws/c/dist", "../out"),
        project("/ws/d", "dist"),
        project("/ws", "../lib"),
    ];
    for (recorded, expected) in [
        ("a/../lib", Some("/ws/a")),
        ("b/build/../../lib", Some("/ws/b")),
        ("c/dist/../out", Some("/ws/c")),
        ("lib", None),
        ("d/dist", None),
        ("e/../lib", None),
        ("../lib", None),
    ] {
        assert_eq!(publisher_of(&projects, recorded), expected.map(PathBuf::from), "{recorded}");
    }
}

#[test]
fn a_project_publishes_from_where_its_dependency_manifest_says() {
    let (dir, importer) = project("/ws/a", "../old");
    let (_, dependency) = project("/ws/a", "../new");
    let injected = HashMap::from([(dir.clone(), &dependency)]);
    let declared = [(dir, &importer)];
    let sources = DependencyManifestSources {
        declared: &declared,
        injected: Some(&injected),
        workspace_projects: None,
    };
    let index = OutsidePublishers::index(&sources, Path::new("/ws"));
    let has_copy = |dir: &str, recorded| {
        index
            .of_copy(Path::new(dir), recorded)
            .is_some()
    };
    assert!(has_copy("/ws/new", "a/../new"));
    assert!(!has_copy("/ws/old", "a/../old"));
}
