#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]
use crate::{
    filter::{
        FilterError,
        FilterProjectsOptions,
        FilterWorkspaceProjectsOptions,
        filter_workspace_projects,
    },
    parse_project_selector::ProjectSelector,
};
use indexmap::IndexMap;
use pnpm_workspace_projects_graph::{
    BaseProject,
    DependencyGroups,
    GraphProject,
    ProjectGraph,
    ProjectGraphNode,
};
use std::path::{
    Path,
    PathBuf,
};

#[derive(Clone)]
struct TestPkg {
    root_dir: PathBuf,
    name: Option<String>,
    version: Option<String>,
    deps: Vec<(String, String)>,
    dev_deps: Vec<(String, String)>,
}

impl BaseProject for TestPkg {
    fn root_dir(&self) -> &Path {
        &self.root_dir
    }
    fn manifest_name(&self) -> Option<&str> {
        self.name.as_deref()
    }
    fn merged_dependencies(&self, ignore_dev_deps: bool) -> Vec<(String, String)> {
        let mut merged = self.deps.clone();
        if !ignore_dev_deps {
            merged.extend(self.dev_deps.clone());
        }
        merged
    }
}

impl GraphProject for TestPkg {
    fn manifest_version(&self) -> Option<&str> {
        self.version.as_deref()
    }
    fn dependency_groups(&self, ignore_dev_deps: bool) -> DependencyGroups {
        DependencyGroups {
            dev: (!ignore_dev_deps).then(|| self.dev_deps.clone()),
            prod: self.deps.clone(),
            ..DependencyGroups::default()
        }
    }
}

fn node(root: &str, name: &str, deps: &[&str]) -> (PathBuf, ProjectGraphNode<TestPkg>) {
    (
        PathBuf::from(root),
        ProjectGraphNode {
            package: TestPkg {
                root_dir: PathBuf::from(root),
                name: Some(name.to_string()),
                version: Some("1.0.0".to_string()),
                deps: Vec::new(),
                dev_deps: Vec::new(),
            },
            dependencies: deps.iter().map(PathBuf::from).collect(),
        },
    )
}

fn node_at(root: &Path, name: &str, deps: &[&Path]) -> (PathBuf, ProjectGraphNode<TestPkg>) {
    (
        root.to_path_buf(),
        ProjectGraphNode {
            package: TestPkg {
                root_dir: root.to_path_buf(),
                name: Some(name.to_string()),
                version: Some("1.0.0".to_string()),
                deps: Vec::new(),
                dev_deps: Vec::new(),
            },
            dependencies: deps
                .iter()
                .map(|dep| dep.to_path_buf())
                .collect(),
        },
    )
}

fn filter_projects_options() -> FilterProjectsOptions {
    FilterProjectsOptions {
        prefix: PathBuf::from("/ws"),
        link_workspace_packages: None,
        use_glob_dir_filtering: false,
        workspace_dir: PathBuf::from("/ws"),
        test_pattern: Vec::new(),
        changed_files_ignore_pattern: Vec::new(),
        catalogs: None,
    }
}

/// The shared project graph fixture used across the filter tests.
fn projects_graph() -> ProjectGraph<TestPkg> {
    let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
    for (key, value) in [
        node("/packages/project-0", "project-0", &["/packages/project-1", "/project-5"]),
        node("/packages/project-1", "project-1", &["/project-2", "/project-4"]),
        node("/project-2", "project-2", &[]),
        node("/project-3", "project-3", &[]),
        node("/project-4", "project-4", &[]),
        node("/project-5", "project-5", &[]),
        node("/project-5/packages/project-6", "project-6", &[]),
    ] {
        graph.insert(key, value);
    }
    graph
}

fn selector(name_pattern: Option<&str>) -> ProjectSelector {
    ProjectSelector { name_pattern: name_pattern.map(str::to_string), ..Default::default() }
}

fn selected(graph: &ProjectGraph<TestPkg>, selectors: &[ProjectSelector]) -> Vec<String> {
    filter_workspace_projects(graph, selectors, &FilterWorkspaceProjectsOptions::default())
        .expect("filter should succeed")
        .selected_projects
        .iter()
        .map(|path| path.to_string_lossy())
        .map(std::borrow::Cow::into_owned)
        .collect()
}

fn selected_with_glob(graph: &ProjectGraph<TestPkg>, selectors: &[ProjectSelector]) -> Vec<String> {
    filter_workspace_projects(
        graph,
        selectors,
        &FilterWorkspaceProjectsOptions { use_glob_dir_filtering: true, ..Default::default() },
    )
    .expect("filter should succeed")
    .selected_projects
    .iter()
    .map(|path| path.to_string_lossy())
    .map(std::borrow::Cow::into_owned)
    .collect()
}

#[test]
fn select_only_package_dependencies() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[ProjectSelector {
            traversal: crate::parse_project_selector::DependencyTraversal {
                exclude_self: true,
                include_dependencies: true,
                ..Default::default()
            },
            ..selector(Some("project-1"))
        }],
    );
    assert_eq!(result, ["/project-2", "/project-4"]);
}

#[test]
fn select_package_with_dependencies() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[ProjectSelector {
            traversal: crate::parse_project_selector::DependencyTraversal {
                include_dependencies: true,
                ..Default::default()
            },
            ..selector(Some("project-1"))
        }],
    );
    assert_eq!(result, ["/packages/project-1", "/project-2", "/project-4"]);
}

#[test]
fn shared_dependency_in_diamond_is_walked_once() {
    let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
    for (key, value) in [
        node("/top", "top", &["/left", "/right"]),
        node("/left", "left", &["/shared"]),
        node("/right", "right", &["/shared"]),
        node("/shared", "shared", &[]),
    ] {
        graph.insert(key, value);
    }
    let result = selected(
        &graph,
        &[ProjectSelector {
            traversal: crate::parse_project_selector::DependencyTraversal {
                include_dependencies: true,
                ..Default::default()
            },
            ..selector(Some("top"))
        }],
    );
    assert_eq!(result, ["/top", "/left", "/shared", "/right"]);
}

#[test]
fn select_package_with_dependencies_and_dependents() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[ProjectSelector {
            traversal: crate::parse_project_selector::DependencyTraversal {
                exclude_self: true,
                include_dependencies: true,
                include_dependents: true,
            },
            ..selector(Some("project-1"))
        }],
    );
    assert_eq!(
        result,
        ["/project-2", "/project-4", "/packages/project-0", "/packages/project-1", "/project-5"],
    );
}

#[test]
fn select_package_with_dependents() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[ProjectSelector {
            traversal: crate::parse_project_selector::DependencyTraversal {
                include_dependents: true,
                ..Default::default()
            },
            ..selector(Some("project-2"))
        }],
    );
    assert_eq!(result, ["/project-2", "/packages/project-1", "/packages/project-0"]);
}

#[test]
fn select_dependents_excluding_self() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[ProjectSelector {
            traversal: crate::parse_project_selector::DependencyTraversal {
                exclude_self: true,
                include_dependents: true,
                ..Default::default()
            },
            ..selector(Some("project-2"))
        }],
    );
    assert_eq!(result, ["/packages/project-1", "/packages/project-0"]);
}

#[test]
fn two_selectors_dependencies_and_dependents() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[
            ProjectSelector {
                traversal: crate::parse_project_selector::DependencyTraversal {
                    exclude_self: true,
                    include_dependents: true,
                    ..Default::default()
                },
                ..selector(Some("project-2"))
            },
            ProjectSelector {
                traversal: crate::parse_project_selector::DependencyTraversal {
                    exclude_self: true,
                    include_dependencies: true,
                    ..Default::default()
                },
                ..selector(Some("project-1"))
            },
        ],
    );
    assert_eq!(result, ["/project-2", "/project-4", "/packages/project-1", "/packages/project-0"]);
}

#[test]
fn select_just_a_package_by_name() {
    let graph = projects_graph();
    let result = selected(&graph, &[selector(Some("project-2"))]);
    assert_eq!(result, ["/project-2"]);
}

#[test]
fn select_package_without_specifying_scope() {
    let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
    graph.insert(PathBuf::from("/packages/bar"), node("/packages/bar", "@foo/bar", &[]).1);
    let result = selected(&graph, &[selector(Some("bar"))]);
    assert_eq!(result, ["/packages/bar"]);
}

#[test]
fn scoped_package_with_same_name_picks_exact_match() {
    let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
    graph.insert(
        PathBuf::from("/packages/@foo/bar"),
        node("/packages/@foo/bar", "@foo/bar", &[]).1,
    );
    graph.insert(PathBuf::from("/packages/bar"), node("/packages/bar", "bar", &[]).1);
    let result = selected(&graph, &[selector(Some("bar"))]);
    assert_eq!(result, ["/packages/bar"]);
}

#[test]
fn two_scoped_packages_matching_name_select_none() {
    let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
    graph.insert(
        PathBuf::from("/packages/@foo/bar"),
        node("/packages/@foo/bar", "@foo/bar", &[]).1,
    );
    graph.insert(
        PathBuf::from("/packages/@types/bar"),
        node("/packages/@types/bar", "@types/bar", &[]).1,
    );
    let result = selected(&graph, &[selector(Some("bar"))]);
    assert!(result.is_empty(), "ambiguous scoped match should select nothing, got {result:?}");
}

#[test]
fn select_by_parent_dir() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[ProjectSelector { parent_dir: Some(PathBuf::from("/packages")), ..Default::default() }],
    );
    assert_eq!(result, ["/packages/project-0", "/packages/project-1"]);
}

#[test]
fn select_by_parent_dir_includes_the_project_at_that_dir() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[ProjectSelector { parent_dir: Some(PathBuf::from("/project-5")), ..Default::default() }],
    );
    assert_eq!(result, ["/project-5", "/project-5/packages/project-6"]);
}

#[test]
fn exclude_by_parent_dir_excludes_the_project_at_that_dir() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[ProjectSelector {
            parent_dir: Some(PathBuf::from("/project-5")),
            exclude: true,
            ..Default::default()
        }],
    );
    assert_eq!(
        result,
        ["/packages/project-0", "/packages/project-1", "/project-2", "/project-3", "/project-4"],
    );
}

#[test]
fn select_by_parent_dir_using_glob() {
    let graph = projects_graph();
    let result = selected_with_glob(
        &graph,
        &[ProjectSelector { parent_dir: Some(PathBuf::from("/packages/*")), ..Default::default() }],
    );
    assert_eq!(result, ["/packages/project-0", "/packages/project-1"]);
}

#[test]
fn select_by_parent_dir_using_globstar() {
    let graph = projects_graph();
    let result = selected_with_glob(
        &graph,
        &[ProjectSelector {
            parent_dir: Some(PathBuf::from("/project-5/**")),
            ..Default::default()
        }],
    );
    assert_eq!(result, ["/project-5", "/project-5/packages/project-6"]);
}

#[test]
fn select_by_parent_dir_using_micromatch_wildcards() {
    let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
    for (key, value) in [
        node("/packages/pkg-a", "pkg-a", &[]),
        node("/packages/pkg-b", "pkg-b", &[]),
        node("/packages/pkg-c", "pkg-c", &[]),
    ] {
        graph.insert(key, value);
    }

    let character_class = selected_with_glob(
        &graph,
        &[ProjectSelector {
            parent_dir: Some(PathBuf::from("/packages/pkg-[ab]")),
            ..Default::default()
        }],
    );
    assert_eq!(character_class, ["/packages/pkg-a", "/packages/pkg-b"]);

    let question_mark = selected_with_glob(
        &graph,
        &[ProjectSelector {
            parent_dir: Some(PathBuf::from("/packages/pkg-?")),
            ..Default::default()
        }],
    );
    assert_eq!(question_mark, ["/packages/pkg-a", "/packages/pkg-b", "/packages/pkg-c"]);
}

#[test]
fn select_by_parent_dir_using_brace_alternatives() {
    let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
    for (key, value) in [
        node("/packages/pkg-a", "pkg-a", &[]),
        node("/packages/pkg-b", "pkg-b", &[]),
        node("/packages/pkg-c", "pkg-c", &[]),
    ] {
        graph.insert(key, value);
    }

    let result = selected_with_glob(
        &graph,
        &[ProjectSelector {
            parent_dir: Some(PathBuf::from("/packages/pkg-{a,c}")),
            ..Default::default()
        }],
    );
    assert_eq!(result, ["/packages/pkg-a", "/packages/pkg-c"]);
}

#[test]
fn select_by_parent_dir_with_no_glob() {
    let graph = projects_graph();
    let result = selected_with_glob(
        &graph,
        &[ProjectSelector { parent_dir: Some(PathBuf::from("/project-5")), ..Default::default() }],
    );
    assert_eq!(result, ["/project-5"]);
}

#[test]
fn returns_unmatched_filters() {
    let graph = projects_graph();
    let result = filter_workspace_projects(
        &graph,
        &[ProjectSelector {
            traversal: crate::parse_project_selector::DependencyTraversal {
                exclude_self: true,
                include_dependencies: true,
                ..Default::default()
            },
            ..selector(Some("project-7"))
        }],
        &FilterWorkspaceProjectsOptions::default(),
    )
    .unwrap();
    assert!(result.selected_projects.is_empty());
    assert_eq!(result.unmatched_filters, ["project-7"]);
}

#[test]
fn select_all_packages_except_one() {
    let graph = projects_graph();
    let result =
        selected(&graph, &[ProjectSelector { exclude: true, ..selector(Some("project-1")) }]);
    let expected: Vec<String> = projects_graph()
        .keys()
        .map(|path| path.to_string_lossy())
        .map(std::borrow::Cow::into_owned)
        .filter(|path| path != "/packages/project-1")
        .collect();
    assert_eq!(result, expected);
}

#[test]
fn select_by_parent_dir_and_exclude_by_pattern() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[
            ProjectSelector { parent_dir: Some(PathBuf::from("/packages")), ..Default::default() },
            ProjectSelector { exclude: true, ..selector(Some("*-1")) },
        ],
    );
    assert_eq!(result, ["/packages/project-0"]);
}

#[test]
fn select_by_parent_dir_glob_and_exclude_by_pattern() {
    let graph = projects_graph();
    let result = selected_with_glob(
        &graph,
        &[
            ProjectSelector {
                parent_dir: Some(PathBuf::from("/packages/*")),
                ..Default::default()
            },
            ProjectSelector { exclude: true, ..selector(Some("*-1")) },
        ],
    );
    assert_eq!(result, ["/packages/project-0"]);
}

#[test]
fn exclude_broad_directory_then_reinclude_specific_package_by_name() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[
            ProjectSelector {
                exclude: true,
                parent_dir: Some(PathBuf::from("/packages")),
                ..Default::default()
            },
            selector(Some("project-1")),
        ],
    );
    assert_eq!(
        result,
        [
            "/project-2",
            "/project-3",
            "/project-4",
            "/project-5",
            "/project-5/packages/project-6",
            "/packages/project-1",
        ],
    );
}

#[test]
fn include_all_exclude_broad_directory_then_reinclude_specific_package() {
    let graph = projects_graph();
    let result = selected_with_glob(
        &graph,
        &[
            ProjectSelector { parent_dir: Some(PathBuf::from("/**")), ..Default::default() },
            ProjectSelector {
                exclude: true,
                parent_dir: Some(PathBuf::from("/packages/**")),
                ..Default::default()
            },
            ProjectSelector {
                parent_dir: Some(PathBuf::from("/packages/project-1")),
                ..Default::default()
            },
        ],
    );
    assert_eq!(
        result,
        [
            "/project-2",
            "/project-3",
            "/project-4",
            "/project-5",
            "/project-5/packages/project-6",
            "/packages/project-1",
        ],
    );
}

#[test]
fn select_by_parent_dir_then_name_pattern() {
    let graph = projects_graph();
    let result = selected(
        &graph,
        &[ProjectSelector {
            parent_dir: Some(PathBuf::from("/packages")),
            name_pattern: Some("*-0".to_string()),
            ..Default::default()
        }],
    );
    assert_eq!(result, ["/packages/project-0"]);
}

#[test]
fn selector_without_name_dir_or_diff_is_unsupported() {
    let graph = projects_graph();
    let error = filter_workspace_projects(
        &graph,
        &[ProjectSelector {
            traversal: crate::parse_project_selector::DependencyTraversal {
                include_dependencies: true,
                ..Default::default()
            },
            ..Default::default()
        }],
        &FilterWorkspaceProjectsOptions::default(),
    )
    .unwrap_err();
    assert!(matches!(error, FilterError::UnsupportedSelector { .. }));
}

#[test]
fn is_subdir_contract() {
    use super::is_subdir;
    assert!(!is_subdir(Path::new("/abs/parent"), Path::new("relative/child")));
    assert!(is_subdir(Path::new("/abs"), Path::new("/abs/child")));
    assert!(is_subdir(Path::new("/abs"), Path::new("/abs")));
    assert!(!is_subdir(Path::new("/abs"), Path::new("/absolute")));
    assert!(!is_subdir(Path::new("/abs/child"), Path::new("/abs")));
}

/// The `[<since>]` changed-packages selector tests. Each builds a real git
/// repository in a temp directory.
mod changed_packages {
    mod catalog_overrides;
    mod directory_globs;
    mod git_pathnames;

    use super::{
        TestPkg,
        graph_project,
        node_at,
    };
    use crate::{
        filter::{
            FilterError,
            FilterWorkspaceProjectsOptions,
            filter_workspace_projects,
        },
        parse_project_selector::ProjectSelector,
    };
    use command_extra::CommandExtra;
    use indexmap::IndexMap;
    use pnpm_workspace_projects_graph::{
        ProjectGraph,
        ProjectGraphNode,
    };
    use std::{
        fs,
        path::Path,
        process::Command,
    };
    use tempfile::TempDir;

    fn git(cwd: &Path, args: &[&str]) {
        let output = Command::new("git")
            .with_args(args)
            .with_current_dir(cwd)
            .output()
            .expect("spawn git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr),
        );
    }

    fn init_repo(dir: &Path) {
        git(dir, &["init", "--initial-branch=main"]);
        git(dir, &["config", "user.email", "x@y.z"]);
        git(dir, &["config", "user.name", "xyz"]);
        git(dir, &["commit", "--allow-empty", "--allow-empty-message", "-m", "", "--no-gpg-sign"]);
    }

    fn commit_all(dir: &Path) {
        git(dir, &["add", "."]);
        git(dir, &["commit", "--allow-empty-message", "-m", "", "--no-gpg-sign"]);
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().expect("file path has a parent"))
            .expect("create parent dirs");
        fs::write(path, "").expect("write file");
    }

    fn graph_of(dirs: &[&Path]) -> ProjectGraph<TestPkg> {
        let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
        for (index, dir) in dirs.iter().enumerate() {
            let (key, value) = node_at(dir, &format!("package-{index}"), &[]);
            graph.insert(key, value);
        }
        graph
    }

    fn selected(
        graph: &ProjectGraph<TestPkg>,
        selectors: &[ProjectSelector],
        opts: &FilterWorkspaceProjectsOptions,
    ) -> Vec<String> {
        filter_workspace_projects(graph, selectors, opts)
            .expect("filter should succeed")
            .selected_projects
            .iter()
            .map(|path| path.to_string_lossy())
            .map(std::borrow::Cow::into_owned)
            .collect()
    }

    fn diff_selector(since: &str) -> ProjectSelector {
        ProjectSelector { diff: Some(since.to_string()), ..Default::default() }
    }

    #[test]
    fn select_changed_packages() {
        let workspace = TempDir::new().expect("create tempdir");
        let workspace_dir = workspace.path();
        init_repo(workspace_dir);

        let pkg_1_dir = workspace_dir.join("package-1");
        touch(&pkg_1_dir.join("file1.js"));
        let pkg_2_dir = workspace_dir.join("package-2");
        touch(&pkg_2_dir.join("file2.js"));
        let pkg_3_dir = workspace_dir.join("package-3");
        fs::create_dir_all(&pkg_3_dir).expect("create package-3");
        let pkg_kor_dir = workspace_dir.join("package-kor");
        touch(&pkg_kor_dir.join("fileKor한글.js"));
        commit_all(workspace_dir);

        let pkg_20_dir = workspace_dir.join("package-20");

        let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
        for (key, value) in [
            node_at(workspace_dir, "root", &[]),
            node_at(&pkg_1_dir, "package-1", &[]),
            node_at(&pkg_2_dir, "package-2", &[]),
            node_at(&pkg_3_dir, "package-3", &[&pkg_2_dir]),
            node_at(&pkg_kor_dir, "package-kor", &[]),
            node_at(&pkg_20_dir, "package-20", &[]),
        ] {
            graph.insert(key, value);
        }

        let opts = FilterWorkspaceProjectsOptions {
            workspace_dir: workspace_dir.to_path_buf(),
            ..Default::default()
        };
        let path_of = |dir: &Path| dir.to_string_lossy().into_owned();

        assert_eq!(
            selected(&graph, &[diff_selector("HEAD~1")], &opts),
            [path_of(&pkg_1_dir), path_of(&pkg_2_dir), path_of(&pkg_kor_dir)],
        );

        assert_eq!(
            selected(
                &graph,
                &[ProjectSelector {
                    parent_dir: Some(pkg_2_dir.clone()),
                    ..diff_selector("HEAD~1")
                }],
                &opts,
            ),
            [path_of(&pkg_2_dir)],
        );

        assert_eq!(
            selected(
                &graph,
                &[ProjectSelector {
                    name_pattern: Some("package-2*".to_string()),
                    ..diff_selector("HEAD~1")
                }],
                &opts,
            ),
            [path_of(&pkg_2_dir)],
        );

        // `package-2`'s only change matches `testPattern`, so it is
        // selected itself but its dependent `package-3` is not.
        assert_eq!(
            selected(
                &graph,
                &[ProjectSelector {
                    traversal: crate::parse_project_selector::DependencyTraversal {
                        include_dependents: true,
                        ..Default::default()
                    },
                    ..diff_selector("HEAD~1")
                }],
                &FilterWorkspaceProjectsOptions {
                    test_pattern: vec!["*/file2.js".to_string()],
                    ..opts.clone()
                },
            ),
            [path_of(&pkg_1_dir), path_of(&pkg_kor_dir), path_of(&pkg_2_dir)],
        );

        // Changed files matching `changedFilesIgnorePattern` don't count
        // as changes at all.
        assert_eq!(
            selected(
                &graph,
                &[diff_selector("HEAD~1")],
                &FilterWorkspaceProjectsOptions {
                    changed_files_ignore_pattern: vec!["*/file2.js".to_string()],
                    ..opts
                },
            ),
            [path_of(&pkg_1_dir), path_of(&pkg_kor_dir)],
        );
    }

    #[test]
    fn named_diff_filters_match_source_and_test_only_changes_together() {
        let workspace = TempDir::new().expect("create tempdir");
        let root = workspace.path();
        init_repo(root);
        let app = root.join("app");
        let lib = root.join("lib");
        touch(&app.join("source.js"));
        touch(&lib.join("test.js"));
        commit_all(root);

        let graph: ProjectGraph<TestPkg> =
            [node_at(&app, "@one/pkg", &[&lib]), node_at(&lib, "@two/pkg", &[])]
                .into_iter()
                .collect();
        let opts = FilterWorkspaceProjectsOptions {
            workspace_dir: root.to_path_buf(),
            test_pattern: vec!["*/test.js".to_string()],
            ..Default::default()
        };
        let select = |pattern: &str| {
            let mut selector = diff_selector("HEAD~1");
            selector.name_pattern = Some(pattern.to_string());
            selector.traversal.include_dependents = true;
            filter_workspace_projects(&graph, &[selector], &opts).expect("filter changed projects")
        };
        assert_eq!(select("@one/*").selected_projects, [app]);
        let tests = select("@two/pkg");
        dbg!(&tests);
        assert_eq!(tests.selected_projects, [lib]);
        assert!(tests.unmatched_filters.is_empty());
        let ambiguous = select("pkg");
        dbg!(&ambiguous);
        assert!(ambiguous.selected_projects.is_empty());
        assert_eq!(ambiguous.unmatched_filters, ["pkg"]);
    }

    #[test]
    fn select_changed_packages_when_file_moved_between_packages() {
        let workspace = TempDir::new().expect("create tempdir");
        let workspace_dir = workspace.path();
        init_repo(workspace_dir);
        git(workspace_dir, &["config", "diff.renames", "true"]);

        let pkg_1_dir = workspace_dir.join("package-1");
        let pkg_2_dir = workspace_dir.join("package-2");
        touch(&pkg_1_dir.join("moved-file.js"));
        fs::write(pkg_1_dir.join("moved-file.js"), "export const a = 1;\n")
            .expect("write moved-file");
        fs::create_dir_all(&pkg_2_dir).expect("create package-2");
        commit_all(workspace_dir);

        git(
            workspace_dir,
            &[
                "mv",
                &pkg_1_dir.join("moved-file.js").to_string_lossy(),
                &pkg_2_dir.join("moved-file.js").to_string_lossy(),
            ],
        );
        commit_all(workspace_dir);

        let graph = graph_of(&[workspace_dir, &pkg_1_dir, &pkg_2_dir]);

        let opts = FilterWorkspaceProjectsOptions {
            workspace_dir: workspace_dir.to_path_buf(),
            ..Default::default()
        };
        let path_of = |dir: &Path| dir.to_string_lossy().into_owned();

        let mut actual = selected(&graph, &[diff_selector("HEAD~1")], &opts);
        actual.sort();
        let mut expected = vec![path_of(&pkg_1_dir), path_of(&pkg_2_dir)];
        expected.sort();
        assert_eq!(actual, expected);
    }

    #[test]
    fn select_changed_packages_under_git_worktree() {
        let main_repo = TempDir::new().expect("create tempdir");
        let main_repo_dir = main_repo.path();
        init_repo(main_repo_dir);
        touch(&main_repo_dir.join("package-a").join("file.js"));
        touch(&main_repo_dir.join("package-b").join("file.js"));
        touch(&main_repo_dir.join("package-c").join("file.js"));
        commit_all(main_repo_dir);

        let worktree_parent = TempDir::new().expect("create tempdir");
        let worktree_dir = worktree_parent.path().join("worktree");
        git(
            main_repo_dir,
            &["worktree", "add", "-b", "worktree-branch", &worktree_dir.to_string_lossy(), "main"],
        );

        let pkg_a_dir = worktree_dir.join("package-a");
        touch(&pkg_a_dir.join("new-file.js"));
        commit_all(&worktree_dir);

        let graph = graph_of(&[
            &worktree_dir,
            &pkg_a_dir,
            &worktree_dir.join("package-b"),
            &worktree_dir.join("package-c"),
        ]);

        assert_eq!(
            selected(
                &graph,
                &[diff_selector("HEAD~1")],
                &FilterWorkspaceProjectsOptions {
                    workspace_dir: worktree_dir,
                    ..Default::default()
                },
            ),
            [pkg_a_dir.to_string_lossy().into_owned()],
        );
    }

    #[test]
    fn changed_file_outside_every_project_has_no_owner() {
        let workspace = TempDir::new().expect("create tempdir");
        let workspace_dir = workspace.path();
        init_repo(workspace_dir);
        let pkg_a_dir = workspace_dir.join("package-a");
        touch(&pkg_a_dir.join("file.js"));
        commit_all(workspace_dir);

        fs::write(pkg_a_dir.join("file.js"), "changed").expect("write file.js");
        touch(&workspace_dir.join("README.md"));
        commit_all(workspace_dir);

        let changed = crate::get_changed_projects::get_changed_projects(
            vec![pkg_a_dir.clone()],
            "HEAD~1",
            &crate::get_changed_projects::GetChangedProjectsOptions {
                workspace_dir,
                working_dir: None,
                test_pattern: &[],
                changed_files_ignore_pattern: &[],
                project_dependencies: None,
                use_glob_dir_filtering: false,
                include_untracked: false,
            },
        )
        .expect("get changed projects");
        assert_eq!(changed.changed_projects, [pkg_a_dir]);
        assert_eq!(changed.ignore_dependent_for_projects, Vec::<std::path::PathBuf>::new());
    }

    #[test]
    fn selection_fails_for_nonexistent_diff_branch() {
        let workspace = TempDir::new().expect("create tempdir");
        init_repo(workspace.path());
        let graph = graph_of(&[&workspace.path().join("package-a")]);

        let error = filter_workspace_projects(
            &graph,
            &[diff_selector("branch-does-no-exist")],
            &FilterWorkspaceProjectsOptions {
                workspace_dir: workspace.path().to_path_buf(),
                ..Default::default()
            },
        )
        .unwrap_err();

        dbg!(&error);
        assert!(matches!(error, FilterError::FilterChanged { .. }));
        assert_eq!(
            error.to_string(),
            "Filtering by changed packages failed. fatal: bad revision 'branch-does-no-exist'",
        );
    }

    #[test]
    fn select_changed_packages_since_merge_base() {
        let workspace = TempDir::new().expect("create tempdir");
        let workspace_dir = workspace.path();
        init_repo(workspace_dir);
        let pkg_a_dir = workspace_dir.join("package-a");
        let pkg_b_dir = workspace_dir.join("package-b");
        let pkg_c_dir = workspace_dir.join("package-c");
        for dir in [&pkg_a_dir, &pkg_b_dir, &pkg_c_dir] {
            touch(&dir.join("file.js"));
        }
        commit_all(workspace_dir);

        git(workspace_dir, &["checkout", "-b", "feature"]);
        fs::write(pkg_a_dir.join("feature.js"), "feature").expect("write file");
        commit_all(workspace_dir);

        git(workspace_dir, &["checkout", "main"]);
        fs::write(pkg_b_dir.join("main.js"), "main").expect("write file");
        commit_all(workspace_dir);

        git(workspace_dir, &["checkout", "feature"]);
        fs::write(pkg_c_dir.join("file.js"), "uncommitted").expect("write file");

        let graph = graph_of(&[&pkg_a_dir, &pkg_b_dir, &pkg_c_dir]);

        assert_eq!(
            selected(
                &graph,
                &[diff_selector("main")],
                &FilterWorkspaceProjectsOptions {
                    workspace_dir: workspace_dir.to_path_buf(),
                    ..Default::default()
                },
            ),
            [pkg_a_dir.to_string_lossy().into_owned(), pkg_c_dir.to_string_lossy().into_owned()],
        );
    }

    /// An option-like `<since>` must not be parsed as a git option:
    /// without `--end-of-options`, `[--output=<path>]` would make
    /// `git diff` write its output to an arbitrary file and exit 0.
    #[test]
    fn option_like_diff_ref_is_rejected_as_bad_revision() {
        let workspace = TempDir::new().expect("create tempdir");
        init_repo(workspace.path());
        touch(
            &workspace
                .path()
                .join("package-a")
                .join("file.js"),
        );
        commit_all(workspace.path());
        let graph = graph_of(&[&workspace.path().join("package-a")]);

        let evil_output = workspace.path().join("evil.txt");
        let error = filter_workspace_projects(
            &graph,
            &[diff_selector(&format!("--output={}", evil_output.to_string_lossy()))],
            &FilterWorkspaceProjectsOptions {
                workspace_dir: workspace.path().to_path_buf(),
                ..Default::default()
            },
        )
        .unwrap_err();

        dbg!(&error);
        assert!(matches!(error, FilterError::FilterChanged { .. }));
        assert!(
            error.to_string().contains("bad revision"),
            "git must treat the option-like ref as a revision, got: {error}",
        );
        assert!(!evil_output.exists(), "the ref must not be honored as a git option");
    }

    /// A worktree checked out *inside* another repository's tree still
    /// resolves diff paths against the worktree root: the nearest
    /// `.git` entry is the worktree's `.git` file, even though an
    /// ancestor has a `.git` directory.
    #[test]
    fn select_changed_packages_under_git_worktree_nested_in_main_repo() {
        let main_repo = TempDir::new().expect("create tempdir");
        let main_repo_dir = main_repo.path();
        init_repo(main_repo_dir);
        touch(&main_repo_dir.join("package-a").join("file.js"));
        touch(&main_repo_dir.join("package-b").join("file.js"));
        commit_all(main_repo_dir);

        let worktree_dir = main_repo_dir.join("worktrees").join("feature");
        git(
            main_repo_dir,
            &["worktree", "add", "-b", "feature", &worktree_dir.to_string_lossy(), "main"],
        );

        let pkg_a_dir = worktree_dir.join("package-a");
        touch(&pkg_a_dir.join("new-file.js"));
        commit_all(&worktree_dir);

        let graph = graph_of(&[&worktree_dir, &pkg_a_dir, &worktree_dir.join("package-b")]);

        assert_eq!(
            selected(
                &graph,
                &[diff_selector("HEAD~1")],
                &FilterWorkspaceProjectsOptions {
                    workspace_dir: worktree_dir,
                    ..Default::default()
                },
            ),
            [pkg_a_dir.to_string_lossy().into_owned()],
        );
    }

    #[test]
    fn select_changed_packages_in_nested_workspace_with_diff_relative_config() {
        let repo = TempDir::new().expect("create tempdir");
        let repo_dir = repo.path();
        init_repo(repo_dir);
        git(repo_dir, &["config", "diff.relative", "true"]);

        let ws_dir = repo_dir.join("nested");
        let pkg_a_dir = ws_dir.join("package-a");
        let pkg_b_dir = ws_dir.join("package-b");
        touch(&pkg_a_dir.join("file.js"));
        touch(&pkg_b_dir.join("file.js"));
        commit_all(repo_dir);

        fs::write(pkg_a_dir.join("file.js"), "changed").expect("write file");

        let graph = graph_of(&[&pkg_a_dir, &pkg_b_dir]);

        assert_eq!(
            selected(
                &graph,
                &[diff_selector("HEAD")],
                &FilterWorkspaceProjectsOptions { workspace_dir: ws_dir, ..Default::default() },
            ),
            [pkg_a_dir.to_string_lossy().into_owned()],
        );
    }

    #[test]
    fn select_packages_with_catalog_changes() {
        let workspace = TempDir::new().expect("create tempdir");
        let workspace_dir = workspace.path();
        init_repo(workspace_dir);

        let pkg_a_dir = workspace_dir.join("packages").join("pkg-a");
        let pkg_b_dir = workspace_dir.join("packages").join("pkg-b");
        let pkg_c_dir = workspace_dir.join("packages").join("pkg-c");
        let pkg_d_dir = workspace_dir.join("packages").join("pkg-d");

        fs::create_dir_all(&pkg_a_dir).expect("create pkg-a");
        fs::create_dir_all(&pkg_b_dir).expect("create pkg-b");
        fs::create_dir_all(&pkg_c_dir).expect("create pkg-c");
        fs::create_dir_all(&pkg_d_dir).expect("create pkg-d");

        fs::write(
            workspace_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ncatalog:\n  foo: ^1.0.0\ncatalogs:\n  react18:\n    react: ^18.0.0\n",
        ).expect("write workspace manifest");

        fs::write(
            pkg_a_dir.join("package.json"),
            r#"{"name": "pkg-a", "version": "1.0.0", "dependencies": {"foo": "catalog:"}}"#,
        )
        .expect("write pkg-a package.json");

        fs::write(
            pkg_b_dir.join("package.json"),
            r#"{"name": "pkg-b", "version": "1.0.0", "dependencies": {"react": "catalog:react18"}}"#,
        ).expect("write pkg-b package.json");

        fs::write(
            pkg_c_dir.join("package.json"),
            r#"{"name": "pkg-c", "version": "1.0.0", "dependencies": {"bar": "^1.0.0"}}"#,
        )
        .expect("write pkg-c package.json");

        fs::write(
            pkg_d_dir.join("package.json"),
            r#"{"name": "pkg-d", "version": "1.0.0", "dependencies": {"pkg-a": "workspace:*"}}"#,
        )
        .expect("write pkg-d package.json");

        commit_all(workspace_dir);

        // Update default catalog: foo -> ^1.1.0
        fs::write(
            workspace_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ncatalog:\n  foo: ^1.1.0\ncatalogs:\n  react18:\n    react: ^18.0.0\n",
        ).expect("update workspace manifest");

        let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
        let make_node = |root: &Path, name: &str, deps: &[(&str, &str)], graph_deps: &[&Path]| {
            (
                root.to_path_buf(),
                ProjectGraphNode {
                    package: TestPkg {
                        root_dir: root.to_path_buf(),
                        name: Some(name.to_string()),
                        version: Some("1.0.0".to_string()),
                        deps: deps
                            .iter()
                            .map(|(n, s)| (n.to_string(), s.to_string()))
                            .collect(),
                        dev_deps: Vec::new(),
                    },
                    dependencies: graph_deps
                        .iter()
                        .map(|d| d.to_path_buf())
                        .collect(),
                },
            )
        };

        let (k_a, n_a) = make_node(&pkg_a_dir, "pkg-a", &[("foo", "catalog:")], &[]);
        let (k_b, n_b) = make_node(&pkg_b_dir, "pkg-b", &[("react", "catalog:react18")], &[]);
        let (k_c, n_c) = make_node(&pkg_c_dir, "pkg-c", &[("bar", "^1.0.0")], &[]);
        let (k_d, n_d) = make_node(&pkg_d_dir, "pkg-d", &[("pkg-a", "workspace:*")], &[&pkg_a_dir]);

        graph.insert(k_a, n_a);
        graph.insert(k_b, n_b);
        graph.insert(k_c, n_c);
        graph.insert(k_d, n_d);

        let opts = FilterWorkspaceProjectsOptions {
            workspace_dir: workspace_dir.to_path_buf(),
            ..Default::default()
        };
        let path_of = |dir: &Path| dir.to_string_lossy().into_owned();

        // Direct diff selector detects pkg-a
        assert_eq!(selected(&graph, &[diff_selector("HEAD")], &opts), [path_of(&pkg_a_dir)]);

        // Include dependents detects pkg-a and pkg-d
        assert_eq!(
            selected(
                &graph,
                &[ProjectSelector {
                    traversal: crate::parse_project_selector::DependencyTraversal {
                        include_dependents: true,
                        ..Default::default()
                    },
                    ..diff_selector("HEAD")
                }],
                &opts,
            ),
            [path_of(&pkg_a_dir), path_of(&pkg_d_dir)],
        );

        // Update named catalog: react18 -> react: ^18.2.0
        fs::write(
            workspace_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ncatalog:\n  foo: ^1.0.0\ncatalogs:\n  react18:\n    react: ^18.2.0\n",
        ).expect("update workspace manifest");

        assert_eq!(selected(&graph, &[diff_selector("HEAD")], &opts), [path_of(&pkg_b_dir)]);

        // Non-catalog change in pnpm-workspace.yaml does not select packages
        fs::write(
            workspace_dir.join("pnpm-workspace.yaml"),
            "# Comment only\npackages:\n  - 'packages/*'\ncatalog:\n  foo: ^1.0.0\ncatalogs:\n  react18:\n    react: ^18.0.0\n",
        ).expect("update workspace manifest");

        let empty: [String; 0] = [];
        assert_eq!(selected(&graph, &[diff_selector("HEAD")], &opts), empty);

        // Selector with parent_dir selects pkg-a when scoped to pkg-a
        fs::write(
            workspace_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ncatalog:\n  foo: ^1.2.0\ncatalogs:\n  react18:\n    react: ^18.0.0\n",
        ).expect("update workspace manifest");

        assert_eq!(
            selected(
                &graph,
                &[ProjectSelector { parent_dir: Some(pkg_a_dir.clone()), ..diff_selector("HEAD") }],
                &opts,
            ),
            [path_of(&pkg_a_dir)],
        );

        // Selector scoped to pkg-b does not select pkg-a or pkg-b
        assert_eq!(
            selected(
                &graph,
                &[ProjectSelector { parent_dir: Some(pkg_b_dir), ..diff_selector("HEAD") }],
                &opts,
            ),
            empty,
        );

        // Selector scoped by glob packages/* selects pkg-a
        assert_eq!(
            selected(
                &graph,
                &[ProjectSelector {
                    parent_dir: Some(workspace_dir.join("packages/*")),
                    use_glob_dir_filtering: Some(true),
                    ..diff_selector("HEAD")
                }],
                &opts,
            ),
            [path_of(&pkg_a_dir)],
        );
    }

    #[test]
    fn select_changed_catalogs_in_nested_workspace() {
        let repo = TempDir::new().expect("create tempdir");
        let repo_dir = repo.path();
        init_repo(repo_dir);

        let ws_dir = repo_dir.join("nested").join("ws");
        let pkg_a_dir = ws_dir.join("packages").join("pkg-a");
        let pkg_b_dir = ws_dir.join("packages").join("pkg-b");
        fs::create_dir_all(&pkg_a_dir).expect("create pkg-a");
        fs::create_dir_all(&pkg_b_dir).expect("create pkg-b");

        fs::write(
            ws_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ncatalog:\n  foo: ^1.0.0\n",
        )
        .expect("write workspace manifest");
        fs::write(
            pkg_a_dir.join("package.json"),
            r#"{"name":"pkg-a","version":"1.0.0","dependencies":{"foo":"catalog:"}}"#,
        )
        .expect("write pkg-a package.json");
        fs::write(
            pkg_b_dir.join("package.json"),
            r#"{"name":"pkg-b","version":"1.0.0","dependencies":{"bar":"^1.0.0"}}"#,
        )
        .expect("write pkg-b package.json");

        commit_all(repo_dir);

        fs::write(
            ws_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ncatalog:\n  foo: ^1.1.0\n",
        )
        .expect("update workspace manifest");

        let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
        graph.insert(
            pkg_a_dir.clone(),
            ProjectGraphNode {
                package: graph_project(
                    &pkg_a_dir.to_string_lossy(),
                    "pkg-a",
                    &[("foo", "catalog:")],
                ),
                dependencies: Vec::new(),
            },
        );
        graph.insert(
            pkg_b_dir.clone(),
            ProjectGraphNode {
                package: graph_project(&pkg_b_dir.to_string_lossy(), "pkg-b", &[("bar", "^1.0.0")]),
                dependencies: Vec::new(),
            },
        );

        let opts = FilterWorkspaceProjectsOptions { workspace_dir: ws_dir, ..Default::default() };
        let path_of = |dir: &Path| dir.to_string_lossy().into_owned();

        assert_eq!(
            selected(
                &graph,
                &[ProjectSelector { parent_dir: Some(pkg_a_dir.clone()), ..diff_selector("HEAD") }],
                &opts,
            ),
            [path_of(&pkg_a_dir)],
        );

        let empty: [String; 0] = [];
        assert_eq!(
            selected(
                &graph,
                &[ProjectSelector { parent_dir: Some(pkg_b_dir), ..diff_selector("HEAD") }],
                &opts,
            ),
            empty,
        );
    }

    #[test]
    fn select_projects_using_a_catalog_changed_in_an_included_file() {
        let repo = TempDir::new().expect("create tempdir");
        let ws_dir = repo.path();
        init_repo(ws_dir);

        let pkg_a_dir = ws_dir.join("packages").join("pkg-a");
        let pkg_b_dir = ws_dir.join("packages").join("pkg-b");
        fs::create_dir_all(&pkg_a_dir).expect("create pkg-a");
        fs::create_dir_all(&pkg_b_dir).expect("create pkg-b");
        fs::create_dir_all(ws_dir.join("config")).expect("create config dir");
        fs::write(
            ws_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ninclude:\n  ./config/catalog.yaml: [catalog]\n",
        )
        .expect("write workspace manifest");
        fs::write(ws_dir.join("config/catalog.yaml"), "catalog:\n  foo: ^1.0.0\n")
            .expect("write catalog file");
        fs::write(
            pkg_a_dir.join("package.json"),
            r#"{"name":"pkg-a","version":"1.0.0","dependencies":{"foo":"catalog:"}}"#,
        )
        .expect("write pkg-a package.json");
        fs::write(
            pkg_b_dir.join("package.json"),
            r#"{"name":"pkg-b","version":"1.0.0","dependencies":{"bar":"^1.0.0"}}"#,
        )
        .expect("write pkg-b package.json");

        commit_all(ws_dir);

        fs::write(ws_dir.join("config/catalog.yaml"), "catalog:\n  foo: ^1.1.0\n")
            .expect("update catalog file");

        let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
        graph.insert(
            pkg_a_dir.clone(),
            ProjectGraphNode {
                package: graph_project(
                    &pkg_a_dir.to_string_lossy(),
                    "pkg-a",
                    &[("foo", "catalog:")],
                ),
                dependencies: Vec::new(),
            },
        );
        graph.insert(
            pkg_b_dir.clone(),
            ProjectGraphNode {
                package: graph_project(&pkg_b_dir.to_string_lossy(), "pkg-b", &[("bar", "^1.0.0")]),
                dependencies: Vec::new(),
            },
        );

        let opts = FilterWorkspaceProjectsOptions {
            workspace_dir: ws_dir.to_path_buf(),
            ..Default::default()
        };
        assert_eq!(
            selected(&graph, &[diff_selector("HEAD")], &opts),
            [pkg_a_dir.to_string_lossy().into_owned()],
        );
    }

    #[cfg(unix)]
    #[test]
    fn select_projects_using_a_catalog_changed_in_a_symlinked_included_file() {
        let repo = TempDir::new().expect("create tempdir");
        let ws_dir = repo.path();
        init_repo(ws_dir);

        let pkg_a_dir = ws_dir.join("packages").join("pkg-a");
        fs::create_dir_all(&pkg_a_dir).expect("create pkg-a");
        fs::create_dir_all(ws_dir.join("shared")).expect("create shared dir");
        fs::write(
            ws_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ninclude:\n  ./catalog.yaml: [catalog]\n",
        )
        .expect("write workspace manifest");
        fs::write(ws_dir.join("shared/catalog.yaml"), "catalog:\n  foo: ^1.0.0\n")
            .expect("write catalog file");
        std::os::unix::fs::symlink("shared/catalog.yaml", ws_dir.join("catalog.yaml"))
            .expect("symlink catalog file");
        fs::write(
            pkg_a_dir.join("package.json"),
            r#"{"name":"pkg-a","version":"1.0.0","dependencies":{"foo":"catalog:"}}"#,
        )
        .expect("write pkg-a package.json");

        commit_all(ws_dir);

        fs::write(ws_dir.join("shared/catalog.yaml"), "catalog:\n  foo: ^1.1.0\n")
            .expect("update catalog file");

        let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
        graph.insert(
            pkg_a_dir.clone(),
            ProjectGraphNode {
                package: graph_project(
                    &pkg_a_dir.to_string_lossy(),
                    "pkg-a",
                    &[("foo", "catalog:")],
                ),
                dependencies: Vec::new(),
            },
        );

        let opts = FilterWorkspaceProjectsOptions {
            workspace_dir: ws_dir.to_path_buf(),
            ..Default::default()
        };
        assert_eq!(
            selected(&graph, &[diff_selector("HEAD")], &opts),
            [pkg_a_dir.to_string_lossy().into_owned()],
        );
    }

    const FOO_CHANGED: &str = "catalog:\n  foo: ^1.1.0\n  bar: ^1.0.0\n";

    /// How a workspace in `<repo>/ws` reaches `<repo>/shared/catalog.yaml`.
    #[derive(Clone, Copy)]
    enum SharedCatalog {
        /// `../shared/catalog.yaml`
        Relative,
        /// `./catalog.yaml`, a symlink to the file
        #[cfg(unix)]
        LinkedFile,
        /// `./config/catalog.yaml`, `config` being a symlink to `../shared`
        #[cfg(unix)]
        LinkedDir,
    }

    /// The projects that changing `<repo>/shared/catalog.yaml` to `updated`
    /// selects in a workspace that includes it as `layout` says. Only
    /// `pkg-a` uses the catalog, for `foo`.
    fn select_after_changing_a_catalog_outside_the_workspace(
        layout: SharedCatalog,
        updated: &str,
    ) -> (Vec<String>, String) {
        let include_spec = match layout {
            SharedCatalog::Relative => "../shared/catalog.yaml",
            #[cfg(unix)]
            SharedCatalog::LinkedFile => "./catalog.yaml",
            #[cfg(unix)]
            SharedCatalog::LinkedDir => "./config/catalog.yaml",
        };
        let repo = TempDir::new().expect("create tempdir");
        init_repo(repo.path());
        let ws_dir = repo.path().join("ws");
        let pkg_a_dir = ws_dir.join("packages").join("pkg-a");
        fs::create_dir_all(&pkg_a_dir).expect("create pkg-a");
        fs::create_dir_all(repo.path().join("shared")).expect("create shared dir");
        let shared = repo.path().join("shared/catalog.yaml");
        fs::write(
            ws_dir.join("pnpm-workspace.yaml"),
            format!("packages:\n  - 'packages/*'\ninclude:\n  {include_spec}: [catalog]\n"),
        )
        .expect("write workspace manifest");
        fs::write(&shared, "catalog:\n  foo: ^1.0.0\n  bar: ^1.0.0\n").expect("write catalog file");
        match layout {
            SharedCatalog::Relative => {}
            #[cfg(unix)]
            SharedCatalog::LinkedFile => {
                std::os::unix::fs::symlink("../shared/catalog.yaml", ws_dir.join("catalog.yaml"))
                    .expect("symlink catalog file");
            }
            #[cfg(unix)]
            SharedCatalog::LinkedDir => {
                std::os::unix::fs::symlink("../shared", ws_dir.join("config"))
                    .expect("symlink config dir");
            }
        }
        fs::write(
            pkg_a_dir.join("package.json"),
            r#"{"name":"pkg-a","version":"1.0.0","dependencies":{"foo":"catalog:"}}"#,
        )
        .expect("write pkg-a package.json");
        commit_all(repo.path());

        fs::write(&shared, updated).expect("update catalog file");

        let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
        graph.insert(
            pkg_a_dir.clone(),
            ProjectGraphNode {
                package: graph_project(
                    &pkg_a_dir.to_string_lossy(),
                    "pkg-a",
                    &[("foo", "catalog:")],
                ),
                dependencies: Vec::new(),
            },
        );
        let opts = FilterWorkspaceProjectsOptions { workspace_dir: ws_dir, ..Default::default() };
        (
            selected(&graph, &[diff_selector("HEAD")], &opts),
            pkg_a_dir.to_string_lossy().into_owned(),
        )
    }

    #[test]
    fn select_projects_using_a_catalog_included_from_outside_the_workspace() {
        let (selected, pkg_a) = select_after_changing_a_catalog_outside_the_workspace(
            SharedCatalog::Relative,
            FOO_CHANGED,
        );
        assert_eq!(selected, [pkg_a]);
    }

    #[cfg(unix)]
    #[test]
    fn select_projects_using_a_catalog_symlinked_from_outside_the_workspace() {
        let (selected, pkg_a) = select_after_changing_a_catalog_outside_the_workspace(
            SharedCatalog::LinkedFile,
            FOO_CHANGED,
        );
        assert_eq!(selected, [pkg_a]);
    }

    #[cfg(unix)]
    #[test]
    fn select_projects_using_a_catalog_included_through_a_symlinked_directory() {
        let (selected, pkg_a) = select_after_changing_a_catalog_outside_the_workspace(
            SharedCatalog::LinkedDir,
            FOO_CHANGED,
        );
        assert_eq!(selected, [pkg_a]);
    }

    #[cfg(unix)]
    #[test]
    fn skip_projects_not_using_an_entry_changed_through_a_symlinked_directory() {
        let (selected, _) = select_after_changing_a_catalog_outside_the_workspace(
            SharedCatalog::LinkedDir,
            "catalog:\n  foo: ^1.0.0\n  bar: ^1.1.0\n",
        );
        assert!(selected.is_empty(), "{selected:?}");
    }

    #[cfg(unix)]
    #[test]
    fn select_projects_using_a_catalog_whose_directory_symlink_is_retargeted() {
        let repo = TempDir::new().expect("create tempdir");
        init_repo(repo.path());
        let ws_dir = repo.path().join("ws");
        let pkg_a_dir = ws_dir.join("packages").join("pkg-a");
        fs::create_dir_all(&pkg_a_dir).expect("create pkg-a");
        for (dir, version) in [("v1", "^1.0.0"), ("v2", "^2.0.0")] {
            fs::create_dir_all(repo.path().join(dir)).expect("create catalog dir");
            fs::write(
                repo.path()
                    .join(dir)
                    .join("catalog.yaml"),
                format!("catalog:\n  foo: {version}\n"),
            )
            .expect("write catalog file");
        }
        fs::write(
            ws_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/*'\ninclude:\n  ./config/catalog.yaml: [catalog]\n",
        )
        .expect("write workspace manifest");
        let link = ws_dir.join("config");
        std::os::unix::fs::symlink("../v1", &link).expect("symlink config dir");
        fs::write(
            pkg_a_dir.join("package.json"),
            r#"{"name":"pkg-a","version":"1.0.0","dependencies":{"foo":"catalog:"}}"#,
        )
        .expect("write pkg-a package.json");
        commit_all(repo.path());

        fs::remove_file(&link).expect("remove link");
        std::os::unix::fs::symlink("../v2", &link).expect("retarget config dir");

        let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
        graph.insert(
            pkg_a_dir.clone(),
            ProjectGraphNode {
                package: graph_project(
                    &pkg_a_dir.to_string_lossy(),
                    "pkg-a",
                    &[("foo", "catalog:")],
                ),
                dependencies: Vec::new(),
            },
        );
        let opts = FilterWorkspaceProjectsOptions { workspace_dir: ws_dir, ..Default::default() };
        assert_eq!(
            selected(&graph, &[diff_selector("HEAD")], &opts),
            [pkg_a_dir.to_string_lossy().into_owned()],
        );
    }

    #[cfg(unix)]
    #[test]
    fn follow_a_symlink_chain_longer_than_eight_links_in_history() {
        let repo = TempDir::new().expect("create tempdir");
        init_repo(repo.path());
        let ws_dir = repo.path().join("ws");
        let pkg_a_dir = ws_dir.join("packages").join("pkg-a");
        fs::create_dir_all(&pkg_a_dir).expect("create pkg-a");
        let shared = ws_dir.join("shared.yaml");
        fs::write(&shared, "catalog:\n  foo: ^1.0.0\n  bar: ^1.0.0\n").expect("write catalog file");
        let mut target = "shared.yaml".to_string();
        for hop in 0..12 {
            let name = format!("link{hop}.yaml");
            std::os::unix::fs::symlink(&target, ws_dir.join(&name)).expect("symlink hop");
            target = name;
        }
        fs::write(
            ws_dir.join("pnpm-workspace.yaml"),
            format!("packages:\n  - 'packages/*'\ninclude:\n  ./{target}: [catalog]\n"),
        )
        .expect("write workspace manifest");
        fs::write(
            pkg_a_dir.join("package.json"),
            r#"{"name":"pkg-a","version":"1.0.0","dependencies":{"foo":"catalog:"}}"#,
        )
        .expect("write pkg-a package.json");
        commit_all(repo.path());

        fs::write(&shared, "catalog:\n  foo: ^1.0.0\n  bar: ^1.1.0\n")
            .expect("update catalog file");
        fs::write(
            ws_dir.join("pnpm-workspace.yaml"),
            format!("packages:\n  - 'packages/*'\ninclude:\n  ./{target}: [catalog]\n# touched\n"),
        )
        .expect("touch workspace manifest");

        let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
        graph.insert(
            pkg_a_dir.clone(),
            ProjectGraphNode {
                package: graph_project(
                    &pkg_a_dir.to_string_lossy(),
                    "pkg-a",
                    &[("foo", "catalog:")],
                ),
                dependencies: Vec::new(),
            },
        );
        let opts = FilterWorkspaceProjectsOptions { workspace_dir: ws_dir, ..Default::default() };
        let selected = selected(&graph, &[diff_selector("HEAD")], &opts);
        assert!(selected.is_empty(), "{selected:?}");
    }

    #[test]
    fn select_nested_projects_matching_glob_scoped_selector() {
        let repo = TempDir::new().expect("create tempdir");
        let workspace_dir = repo.path();
        init_repo(workspace_dir);

        let pkg_a_dir = workspace_dir.join("packages").join("pkg-a");
        let pkg_nested_dir = workspace_dir
            .join("packages")
            .join("nested")
            .join("pkg-nested");
        let outside_dir = workspace_dir.join("other").join("pkg-other");
        fs::create_dir_all(&pkg_a_dir).expect("create pkg-a");
        fs::create_dir_all(&pkg_nested_dir).expect("create pkg-nested");
        fs::create_dir_all(&outside_dir).expect("create outside");

        fs::write(
            workspace_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/**'\n  - 'other/*'\ncatalog:\n  foo: ^1.0.0\n",
        )
        .expect("write workspace manifest");
        fs::write(
            pkg_a_dir.join("package.json"),
            r#"{"name":"pkg-a","version":"1.0.0","dependencies":{"foo":"catalog:"}}"#,
        )
        .expect("write pkg-a package.json");
        fs::write(
            pkg_nested_dir.join("package.json"),
            r#"{"name":"pkg-nested","version":"1.0.0","dependencies":{"foo":"catalog:"}}"#,
        )
        .expect("write pkg-nested package.json");
        fs::write(
            outside_dir.join("package.json"),
            r#"{"name":"pkg-other","version":"1.0.0","dependencies":{"foo":"catalog:"}}"#,
        )
        .expect("write pkg-other package.json");

        commit_all(workspace_dir);

        fs::write(
            workspace_dir.join("pnpm-workspace.yaml"),
            "packages:\n  - 'packages/**'\n  - 'other/*'\ncatalog:\n  foo: ^1.1.0\n",
        )
        .expect("update workspace manifest");

        let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
        for (dir, name) in
            [(&pkg_a_dir, "pkg-a"), (&pkg_nested_dir, "pkg-nested"), (&outside_dir, "pkg-other")]
        {
            graph.insert(
                dir.clone(),
                ProjectGraphNode {
                    package: graph_project(&dir.to_string_lossy(), name, &[("foo", "catalog:")]),
                    dependencies: Vec::new(),
                },
            );
        }

        let opts = FilterWorkspaceProjectsOptions {
            workspace_dir: workspace_dir.to_path_buf(),
            ..Default::default()
        };
        let path_of = |dir: &Path| dir.to_string_lossy().into_owned();

        let mut actual = selected(
            &graph,
            &[ProjectSelector {
                parent_dir: Some(workspace_dir.join("packages/*")),
                use_glob_dir_filtering: Some(true),
                ..diff_selector("HEAD")
            }],
            &opts,
        );
        actual.sort();
        let mut expected = vec![path_of(&pkg_a_dir), path_of(&pkg_nested_dir)];
        expected.sort();
        assert_eq!(actual, expected);
    }
}

fn graph_project(root: &str, name: &str, deps: &[(&str, &str)]) -> TestPkg {
    TestPkg {
        root_dir: PathBuf::from(root),
        name: Some(name.to_string()),
        version: Some("1.0.0".to_string()),
        deps: deps
            .iter()
            .map(|(name, spec)| (name.to_string(), spec.to_string()))
            .collect(),
        dev_deps: Vec::new(),
    }
}

fn project_dirs(result: &crate::filter::FilteredProjects) -> Vec<String> {
    result.selected_projects
        .iter()
        .map(|path| path.to_string_lossy())
        .map(std::borrow::Cow::into_owned)
        .collect()
}

#[test]
fn path_selector_with_no_match_is_reported_unmatched() {
    let graph = projects_graph();
    let result = filter_workspace_projects(
        &graph,
        &[ProjectSelector {
            parent_dir: Some(PathBuf::from("/does-not-exist")),
            ..Default::default()
        }],
        &FilterWorkspaceProjectsOptions::default(),
    )
    .unwrap();
    assert!(result.selected_projects.is_empty());
    assert_eq!(result.unmatched_filters, ["/does-not-exist"]);
}

#[test]
fn multiple_glob_dir_selectors_reuse_normalized_paths_with_mixed_separators() {
    let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
    for (key, value) in [
        node(r"C:\ws\packages\a", "a", &[]),
        node(r"C:\ws\packages\nested\b", "b", &[]),
        node(r"C:\ws\packages\nested\internal", "internal", &[]),
        node("C:/ws/apps/web/", "web", &[]),
    ] {
        graph.insert(key, value);
    }

    let result = selected_with_glob(
        &graph,
        &[
            ProjectSelector {
                parent_dir: Some(PathBuf::from("C:/ws/packages/**")),
                ..Default::default()
            },
            ProjectSelector {
                parent_dir: Some(PathBuf::from("C:/ws/apps/*")),
                ..Default::default()
            },
            ProjectSelector {
                exclude: true,
                parent_dir: Some(PathBuf::from(r"C:\ws\packages\**\internal")),
                ..Default::default()
            },
        ],
    );
    assert_eq!(result, [r"C:\ws\packages\a", r"C:\ws\packages\nested\b", "C:/ws/apps/web/"]);
}

#[test]
fn single_glob_dir_selector_normalizes_mixed_separators() {
    let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
    for (key, value) in [
        node(r"C:\ws\packages\a\", "a", &[]),
        node(r"\\server\share\packages\b", "b", &[]),
        node("C:/ws/apps/web/", "web", &[]),
    ] {
        graph.insert(key, value);
    }

    let result = selected_with_glob(
        &graph,
        &[ProjectSelector {
            parent_dir: Some(PathBuf::from("C:/ws/packages/*")),
            ..Default::default()
        }],
    );
    assert_eq!(result, [r"C:\ws\packages\a\"]);

    let unc_result = selected_with_glob(
        &graph,
        &[ProjectSelector {
            parent_dir: Some(PathBuf::from("//server/share/packages/*")),
            ..Default::default()
        }],
    );
    assert_eq!(unc_result, [r"\\server\share\packages\b"]);
}

#[test]
fn dependency_and_dependent_traversal_across_combined_selectors() {
    let mut graph: ProjectGraph<TestPkg> = IndexMap::new();
    for (key, value) in [
        node("/ws/root", "root", &["/ws/mid"]),
        node("/ws/mid", "mid", &["/ws/leaf"]),
        node("/ws/leaf", "leaf", &[]),
        node("/ws/side", "side", &["/ws/mid"]),
    ] {
        graph.insert(key, value);
    }

    let result = selected(
        &graph,
        &[ProjectSelector {
            traversal: crate::parse_project_selector::DependencyTraversal {
                exclude_self: false,
                include_dependencies: true,
                include_dependents: true,
            },
            ..selector(Some("mid"))
        }],
    );
    assert_eq!(result, ["/ws/mid", "/ws/leaf", "/ws/root", "/ws/side"]);
}

mod graph_selection;
