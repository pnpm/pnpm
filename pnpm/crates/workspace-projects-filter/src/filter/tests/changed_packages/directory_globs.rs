use super::{
    super::TestPkg,
    commit_all,
    graph_of,
    init_repo,
    touch,
};
use crate::{
    FilterWorkspaceProjectsOptions,
    ProjectGraph,
    filter_workspace_projects,
    parse_project_selector,
};
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};
use tempfile::TempDir;

fn select(graph: &ProjectGraph<TestPkg>, root: &Path, raw: &str) -> Vec<PathBuf> {
    let opts = FilterWorkspaceProjectsOptions {
        workspace_dir: root.to_path_buf(),
        use_glob_dir_filtering: true,
        ..Default::default()
    };
    let selector = parse_project_selector(raw, root);
    let result = filter_workspace_projects(graph, &[selector], &opts).expect("filter projects");
    dbg!(result.selected_projects)
}

#[test]
fn changed_directory_glob_matches_project_roots_at_every_depth() {
    let repo = TempDir::new().expect("create tempdir");
    let root = repo.path();
    init_repo(root);
    let button = root.join("packages/ui-button");
    let input = root.join("packages/forms/ui-input");
    let menu = root.join("packages/nav/sub/ui-menu");
    let unchanged = root.join("packages/ui-card");
    let child = unchanged.join("examples");
    let other = root.join("packages/tools");
    let graph = graph_of(&[&button, &input, &menu, &unchanged, &child, &other]);
    touch(&unchanged.join("index.js"));
    commit_all(root);

    for dir in [&button, &input, &menu, &child] {
        touch(&dir.join("index.js"));
    }
    // A matching filename does not make its project a match.
    touch(&other.join("ui-helper.js"));
    commit_all(root);

    let mut expected = select(&graph, root, "{packages/**/ui-*}");
    let changed = select(&graph, root, "[HEAD~1]");
    expected.retain(|dir| changed.contains(dir));
    assert_eq!(expected, [button, input, menu]);
    assert_eq!(select(&graph, root, "{packages/**/ui-*}[HEAD~1]"), expected);
    // A trailing /* retains the recursive behavior of changed-package selectors.
    assert_eq!(select(&graph, root, "{packages/*}[HEAD~1]"), changed);
}

#[test]
fn changed_directory_glob_can_end_in_a_literal_segment() {
    let repo = TempDir::new().expect("create tempdir");
    let root = repo.path();
    init_repo(root);
    let app = root.join("packages/shop/app");
    let nested = root.join("packages/shop/mobile/app");
    for dir in [&app, &nested] {
        touch(&dir.join("index.js"));
    }
    commit_all(root);

    let graph = graph_of(&[&app, &nested]);
    assert_eq!(select(&graph, root, "{packages/*/app}[HEAD~1]"), [app]);
}

#[test]
fn brackets_in_the_workspace_path_are_literal() {
    let temp = TempDir::new().expect("create tempdir");
    let root = temp.path().join("repo[1]");
    fs::create_dir(&root).expect("create workspace");
    init_repo(&root);
    let button = root.join("packages/ui-button");
    let input = root.join("packages/forms/ui-input");
    let graph = graph_of(&[&root, &button, &input]);
    for dir in [&root, &button, &input] {
        touch(&dir.join("index.js"));
    }
    commit_all(&root);

    let direct = select(&graph, &root, "{packages/ui-*}[HEAD~1]");
    assert_eq!(direct, std::slice::from_ref(&button));
    let packages = select(&graph, &root, "{packages/*}[HEAD~1]");
    assert_eq!(packages, [button.clone(), input.clone()]);
    assert_eq!(select(&graph, &root, "{**}[HEAD~1]"), [root, button, input]);
}

#[test]
fn parent_selectors_keep_literal_checkout_ancestors() {
    let temp = TempDir::new().expect("create tempdir");
    let repo = temp.path().join("repo[1]");
    let root = repo.join("ws");
    fs::create_dir_all(&root).expect("create workspace");
    init_repo(&repo);
    let local = root.join("app");
    let button = repo.join("shared/ui-button");
    let other = repo.join("shared/tools");
    let graph = graph_of(&[&local, &button, &other]);
    for dir in [&local, &button, &other] {
        touch(&dir.join("index.js"));
    }
    commit_all(&repo);

    let all = select(&graph, &root, "{..}[HEAD~1]");
    assert_eq!(all, [local, button.clone(), other.clone()]);
    let matched = select(&graph, &root, "{../shared/ui-*}[HEAD~1]");
    assert_eq!(matched, std::slice::from_ref(&button));
    assert_eq!(select(&graph, &root, "{../shared}[HEAD~1]"), [button, other]);
}

#[test]
fn bracketed_directory_keeps_descendants_for_files_and_catalogs() {
    let repo = TempDir::new().expect("create tempdir");
    let root = repo.path();
    init_repo(root);
    let child = root.join("packages/group[1]/child");
    let matched = root.join("packages/group1");
    let other = root.join("packages/group2");
    let mut graph = graph_of(&[&child, &matched, &other]);
    for node in graph.values_mut() {
        node.package.deps = vec![("lib".to_string(), "catalog:".to_string())];
    }
    let manifest = root.join("pnpm-workspace.yaml");
    fs::write(&manifest, "catalog:\n  lib: 1.0.0\n").expect("write catalog");
    commit_all(root);
    for dir in [&child, &matched, &other] {
        touch(&dir.join("index.js"));
    }
    commit_all(root);

    let files = select(&graph, root, "{packages/group[1]}[HEAD~1]");
    fs::write(&manifest, "catalog:\n  lib: 2.0.0\n").expect("update catalog");
    let catalogs = select(&graph, root, "{packages/group[1]}[HEAD]");
    let expected = [child, matched];
    assert_eq!(files, expected);
    assert_eq!(catalogs, expected);
}
