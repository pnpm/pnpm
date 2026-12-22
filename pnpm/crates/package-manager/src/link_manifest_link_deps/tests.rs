use super::{
    PruneManifestLinkDeps,
    WorkspaceLinks,
    link_manifest_link_deps,
    prune_manifest_link_deps,
    workspace_link_target,
};
use pnpm_catalogs_types::{
    Catalog,
    Catalogs,
};
use pnpm_cmd_shim::LinkBinsOptions;
use pnpm_deps_restorer::ImporterModulesDirs;
use pnpm_modules_yaml::IncludedDependencies;
use pnpm_package_manifest::PackageManifest;
use pnpm_reporter::SilentReporter;
use pnpm_resolving_resolver_base::{
    WorkspacePackage,
    WorkspacePackages,
};
use pnpm_testing_utils_registry::fs::is_symlink_or_junction;
use std::fs;
use tempfile::tempdir;

fn manifest_at(dir: &std::path::Path, json: serde_json::Value) -> PackageManifest {
    PackageManifest::from_value(dir.join("package.json"), json)
}

fn modules_dirs(lockfile_dir: &std::path::Path, name: &str) -> ImporterModulesDirs {
    ImporterModulesDirs::new(
        lockfile_dir,
        std::path::Path::new(name),
        std::ffi::OsString::from(name),
    )
}

fn all_dependencies() -> IncludedDependencies {
    IncludedDependencies { dependencies: true, dev_dependencies: true, optional_dependencies: true }
}

#[test]
fn catalog_link_expands_the_home_directory() {
    let workspace = tempdir().unwrap();
    let catalogs = Catalogs::from([(
        "default".to_string(),
        Catalog::from([("example".to_string(), "link:~/example".to_string())]),
    )]);
    let links =
        WorkspaceLinks { packages: None, workspace_dir: workspace.path(), catalogs: &catalogs };
    assert_eq!(
        super::manifest_link_target(
            &workspace.path().join("project"),
            Some(links),
            "example",
            "catalog:",
        ),
        Some(home::home_dir().unwrap().join("example")),
    );
}

/// `link:` specs from the in-memory manifests are materialized as
/// symlinks under the project's `node_modules/`, absolute payloads
/// as-is, relative payloads anchored at the project dir, and the
/// `link:.` self-reference pointing back at the project itself.
/// Non-`link:` specs are left for the lockfile passes.
#[test]
fn links_absolute_relative_and_self_reference_specs() {
    let dir = tempdir().unwrap();
    let project_dir = dir.path().join("project");
    let external = dir.path().join("external-pkg");
    fs::create_dir_all(&project_dir).unwrap();
    fs::create_dir_all(&external).unwrap();
    fs::create_dir_all(dir.path().join("sibling")).unwrap();

    let manifest = manifest_at(
        &project_dir,
        serde_json::json!({
            "name": "project",
            "dependencies": {
                "abs-linked": format!("link:{}", external.display()),
                "rel-linked": "link:../sibling",
                "registry-dep": "^1.0.0",
            },
            "devDependencies": {
                "project": "link:.",
            },
        }),
    );

    link_manifest_link_deps::<SilentReporter>(
        &modules_dirs(dir.path(), "node_modules"),
        &[(project_dir.clone(), &manifest)],
        None,
        None,
        all_dependencies(),
        &LinkBinsOptions::default(),
    )
    .expect("linking succeeds");

    let modules = project_dir.join("node_modules");
    assert!(is_symlink_or_junction(&modules.join("abs-linked")).unwrap());
    assert_eq!(
        fs::canonicalize(modules.join("abs-linked")).unwrap(),
        external.canonicalize().unwrap(),
    );
    assert!(is_symlink_or_junction(&modules.join("rel-linked")).unwrap());
    assert_eq!(
        fs::canonicalize(modules.join("rel-linked")).unwrap(),
        dir.path()
            .join("sibling")
            .canonicalize()
            .unwrap(),
    );
    // `link:.` self-reference resolves back to the project dir.
    assert_eq!(
        fs::canonicalize(modules.join("project")).unwrap(),
        project_dir.canonicalize().unwrap(),
    );
    // Registry specs are not this pass's job.
    assert!(!modules.join("registry-dep").exists());

    drop(dir);
}

#[test]
fn links_workspace_package_selected_by_plain_range() {
    let dir = tempdir().unwrap();
    let project_dir = dir.path().join("packages/app");
    let workspace_dep_dir = dir.path().join("packages/workspace-dep");
    fs::create_dir_all(&project_dir).unwrap();
    fs::create_dir_all(&workspace_dep_dir).unwrap();

    let manifest = manifest_at(
        &project_dir,
        serde_json::json!({
            "name": "app",
            "dependencies": {
                "workspace-dep": "^1.0.0",
                "revisioned": "1.0.0+r1",
                "catalog-dep": "catalog:",
                "no-catalog-entry": "catalog:",
            },
        }),
    );
    let workspace_versions = std::collections::BTreeMap::from([(
        "1.0.0".to_string(),
        WorkspacePackage {
            root_dir: workspace_dep_dir.clone(),
            manifest: serde_json::json!({ "name": "workspace-dep", "version": "1.0.0" }),
            duplicates: Vec::new(),
        },
    )]);
    let workspace_packages = WorkspacePackages::from([
        ("workspace-dep".to_string(), workspace_versions.clone()),
        ("revisioned".to_string(), workspace_versions.clone()),
        ("catalog-dep".to_string(), workspace_versions.clone()),
        ("no-catalog-entry".to_string(), workspace_versions),
    ]);
    let catalogs = Catalogs::from([(
        "default".to_string(),
        Catalog::from([("catalog-dep".to_string(), "^1.0.0".to_string())]),
    )]);

    link_manifest_link_deps::<SilentReporter>(
        &modules_dirs(dir.path(), "node_modules"),
        &[(project_dir.clone(), &manifest)],
        None,
        Some(WorkspaceLinks {
            packages: Some(&workspace_packages),
            workspace_dir: dir.path(),
            catalogs: &catalogs,
        }),
        all_dependencies(),
        &LinkBinsOptions::default(),
    )
    .expect("linking succeeds");

    assert_eq!(
        fs::canonicalize(project_dir.join("node_modules/workspace-dep")).unwrap(),
        workspace_dep_dir.canonicalize().unwrap(),
    );
    assert!(!project_dir.join("node_modules/revisioned").exists());
    assert_eq!(
        fs::canonicalize(project_dir.join("node_modules/catalog-dep")).unwrap(),
        workspace_dep_dir.canonicalize().unwrap(),
    );
    assert!(!project_dir.join("node_modules/no-catalog-entry").exists());
}

/// Re-running the pass replaces a stale symlink (v11 re-link
/// semantics) instead of failing on the existing entry.
#[test]
fn relink_replaces_stale_symlink() {
    let dir = tempdir().unwrap();
    let project_dir = dir.path().join("project");
    let old_target = dir.path().join("old");
    let new_target = dir.path().join("new");
    for d in [&project_dir, &old_target, &new_target] {
        fs::create_dir_all(d).unwrap();
    }
    fs::create_dir_all(project_dir.join("node_modules")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&old_target, project_dir.join("node_modules/dep")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&old_target, project_dir.join("node_modules/dep")).unwrap();

    let manifest = manifest_at(
        &project_dir,
        serde_json::json!({
            "name": "project",
            "dependencies": { "dep": format!("link:{}", new_target.display()) },
        }),
    );
    link_manifest_link_deps::<SilentReporter>(
        &modules_dirs(dir.path(), "node_modules"),
        &[(project_dir.clone(), &manifest)],
        None,
        None,
        all_dependencies(),
        &LinkBinsOptions::default(),
    )
    .expect("relink succeeds");
    assert_eq!(
        fs::canonicalize(project_dir.join("node_modules/dep")).unwrap(),
        new_target.canonicalize().unwrap(),
    );

    drop(dir);
}

/// An alias the lockfile importer already resolves is left to the
/// lockfile passes, even when the manifest spells it as a `link:`,
/// so a `dedupeDirectDeps` decision (no symlink under the importer)
/// is not undone by the manifest pass.
#[test]
fn lockfile_tracked_alias_is_skipped() {
    use pnpm_lockfile::{
        ProjectSnapshot,
        ResolvedDependencyMap,
        ResolvedDependencySpec,
    };

    let dir = tempdir().unwrap();
    let project_dir = dir.path().join("packages/sibling");
    let shared = dir.path().join("packages/shared");
    fs::create_dir_all(&project_dir).unwrap();
    fs::create_dir_all(&shared).unwrap();

    let manifest = manifest_at(
        &project_dir,
        serde_json::json!({
            "name": "sibling",
            "dependencies": { "shared": "link:../shared" },
        }),
    );

    let mut deps = ResolvedDependencyMap::new();
    deps.insert(
        "shared".parse().unwrap(),
        ResolvedDependencySpec {
            specifier: "link:../shared".to_string(),
            version: pnpm_lockfile::ImporterDepVersion::Link("../shared".to_string()),
        },
    );
    let mut importers = std::collections::HashMap::new();
    importers.insert(
        "packages/sibling".to_string(),
        ProjectSnapshot { dependencies: Some(deps), ..ProjectSnapshot::default() },
    );

    link_manifest_link_deps::<SilentReporter>(
        &modules_dirs(dir.path(), "node_modules"),
        &[(project_dir.clone(), &manifest)],
        Some(&importers),
        None,
        all_dependencies(),
        &LinkBinsOptions::default(),
    )
    .expect("pass succeeds");
    assert!(
        !project_dir.join("node_modules/shared").exists(),
        "a lockfile-tracked link alias must be left to the lockfile passes",
    );

    drop(dir);
}

/// A dependency key that is not a valid npm package name (path
/// traversal, absolute path) is rejected before any filesystem write,
/// manifest keys are raw JSON strings and must not escape
/// `node_modules/`.
#[test]
fn traversal_alias_is_rejected_without_writes() {
    let dir = tempdir().unwrap();
    let project_dir = dir.path().join("project");
    let victim = dir.path().join("victim");
    fs::create_dir_all(&project_dir).unwrap();
    fs::create_dir_all(&victim).unwrap();

    for alias in ["../victim", "/abs", "..", r"a\b"] {
        let manifest = manifest_at(
            &project_dir,
            serde_json::json!({
                "name": "project",
                "dependencies": { alias: format!("link:{}", victim.display()) },
            }),
        );
        let result = link_manifest_link_deps::<SilentReporter>(
            &modules_dirs(dir.path(), "node_modules"),
            &[(project_dir.clone(), &manifest)],
            None,
            None,
            all_dependencies(),
            &LinkBinsOptions::default(),
        );
        assert!(
            matches!(result, Err(super::LinkManifestLinkDepsError::InvalidAlias(_))),
            "alias {alias:?} must be rejected",
        );
    }
    // Nothing was written anywhere.
    assert!(!project_dir.join("node_modules").exists());
    assert!(
        victim.exists()
            && fs::read_dir(&victim)
                .unwrap()
                .next()
                .is_none(),
    );

    drop(dir);
}

/// A `modulesDir` override changes where the links land, the pass
/// must follow the configured basename instead of growing a stray
/// `node_modules/` next to the intended tree.
#[test]
fn custom_modules_dir_name_is_honored() {
    let dir = tempdir().unwrap();
    let project_dir = dir.path().join("project");
    let external = dir.path().join("external-pkg");
    fs::create_dir_all(&project_dir).unwrap();
    fs::create_dir_all(&external).unwrap();

    let manifest = manifest_at(
        &project_dir,
        serde_json::json!({
            "name": "project",
            "dependencies": { "dep": format!("link:{}", external.display()) },
        }),
    );
    link_manifest_link_deps::<SilentReporter>(
        &modules_dirs(dir.path(), "custom_modules"),
        &[(project_dir.clone(), &manifest)],
        None,
        None,
        all_dependencies(),
        &LinkBinsOptions::default(),
    )
    .expect("linking succeeds");

    assert_eq!(
        fs::canonicalize(project_dir.join("custom_modules/dep")).unwrap(),
        external.canonicalize().unwrap(),
    );
    assert!(!project_dir.join("node_modules").exists(), "no stray node_modules");

    drop(dir);
}

#[test]
fn the_root_project_links_into_the_configured_modules_dir() {
    let dir = tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let external = dir.path().join("external-pkg");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&external).unwrap();
    let vendor = dir.path().join("vendor");

    let manifest = manifest_at(
        &workspace,
        serde_json::json!({
            "name": "root",
            "dependencies": { "dep": format!("link:{}", external.display()) },
        }),
    );
    link_manifest_link_deps::<SilentReporter>(
        &ImporterModulesDirs::new(&workspace, &vendor, std::ffi::OsString::from("vendor")),
        &[(workspace.clone(), &manifest)],
        None,
        None,
        all_dependencies(),
        &LinkBinsOptions::default(),
    )
    .expect("linking succeeds");

    assert_eq!(fs::canonicalize(vendor.join("dep")).unwrap(), external.canonicalize().unwrap());
    assert!(!workspace.join("vendor").exists());

    drop(dir);
}

/// A manifest-linked dep that declares a `bin` gets its shim in
/// `<modules_dir>/.bin`, matching v11's `linkDirectDeps`. A linked
/// target without a `package.json` (Bit's manifest-less component
/// links) is silently skipped by the bin sweep.
#[test]
fn bins_of_manifest_linked_deps_are_linked() {
    let dir = tempdir().unwrap();
    let project_dir = dir.path().join("project");
    let tool = dir.path().join("tool");
    let bare = dir.path().join("bare");
    fs::create_dir_all(&project_dir).unwrap();
    fs::create_dir_all(&tool).unwrap();
    fs::create_dir_all(&bare).unwrap();
    fs::write(
        tool.join("package.json"),
        serde_json::json!({ "name": "tool", "version": "1.0.0", "bin": { "tool": "cli.js" } })
            .to_string(),
    )
    .unwrap();
    fs::write(tool.join("cli.js"), "#!/usr/bin/env node\n").unwrap();

    let manifest = manifest_at(
        &project_dir,
        serde_json::json!({
            "name": "project",
            "dependencies": {
                "tool": format!("link:{}", tool.display()),
                "bare": format!("link:{}", bare.display()),
            },
        }),
    );
    link_manifest_link_deps::<SilentReporter>(
        &modules_dirs(dir.path(), "node_modules"),
        &[(project_dir.clone(), &manifest)],
        None,
        None,
        all_dependencies(),
        &LinkBinsOptions::default(),
    )
    .expect("linking succeeds");

    let bin_dir = project_dir.join("node_modules/.bin");
    assert!(
        bin_dir.join("tool").exists() || bin_dir.join("tool.exe").exists(),
        "the linked dep's declared bin must land in .bin",
    );
    // The manifest-less link is placed but contributes no bins.
    assert!(project_dir.join("node_modules/bare").exists());

    drop(dir);
}

/// A manifest-linked dep reports its target in `linkedFrom`, so the
/// summary renders `<- <path>` and an embedder's `hideLinkedPkgsDiff` can
/// leave it out.
#[test]
fn reports_link_target_as_linked_from() {
    use pnpm_reporter::{
        AddedRoot,
        LogEvent,
        Reporter,
        RootLog,
        RootMessage,
    };
    use std::sync::Mutex;

    static EVENTS: Mutex<Vec<LogEvent>> = Mutex::new(Vec::new());
    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let dir = tempdir().unwrap();
    let project_dir = dir.path().join("project");
    let external = dir.path().join("external-pkg");
    fs::create_dir_all(&project_dir).unwrap();
    fs::create_dir_all(&external).unwrap();

    let manifest = manifest_at(
        &project_dir,
        serde_json::json!({
            "name": "project",
            "dependencies": { "abs-linked": format!("link:{}", external.display()) },
        }),
    );

    link_manifest_link_deps::<RecordingReporter>(
        &modules_dirs(dir.path(), "node_modules"),
        &[(project_dir, &manifest)],
        None,
        None,
        all_dependencies(),
        &LinkBinsOptions::default(),
    )
    .expect("linking succeeds");

    let captured = EVENTS.lock().unwrap();
    let added: Vec<&AddedRoot> = captured
        .iter()
        .filter_map(|event| match event {
            LogEvent::Root(RootLog {
                message: RootMessage::Added { added, .. },
                ..
            }) => Some(added),
            _ => None,
        })
        .collect();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].name, "abs-linked");
    assert_eq!(added[0].version, None);
    assert_eq!(added[0].linked_from.as_deref(), Some(external.display().to_string().as_str()));

    drop(dir);
}

#[test]
fn a_range_matching_projects_with_the_same_name_and_version_has_no_link_target() {
    let project = |dir: &str| WorkspacePackage {
        root_dir: std::path::PathBuf::from(dir),
        manifest: serde_json::json!({ "name": "dup", "version": "1.0.0" }),
        duplicates: Vec::new(),
    };
    let mut first = project("/repo/a");
    let packages_with = |first: WorkspacePackage| -> WorkspacePackages {
        [("dup".to_string(), [("1.0.0".to_string(), first)].into())].into()
    };
    assert_eq!(
        workspace_link_target(&packages_with(first.clone()), "dup", "^1.0.0"),
        Some(std::path::PathBuf::from("/repo/a")),
    );
    first.duplicates.push(project("/repo/b"));
    assert_eq!(workspace_link_target(&packages_with(first), "dup", "^1.0.0"), None);
}

#[test]
fn excluding_a_group_removes_a_link_to_a_project_with_the_same_name_and_version() {
    let lockfile_dir = tempdir().expect("tempdir");
    let workspace = lockfile_dir.path();
    let project = |dir: &str| WorkspacePackage {
        root_dir: workspace.join(dir),
        manifest: serde_json::json!({ "name": "dup", "version": "1.0.0" }),
        duplicates: Vec::new(),
    };
    let mut first = project("dup-a");
    first.duplicates.push(project("dup-b"));
    let packages: WorkspacePackages =
        [("dup".to_string(), [("1.0.0".to_string(), first)].into())].into();
    fs::create_dir_all(workspace.join("dup-a")).expect("create dup-a");
    let link = workspace.join("node_modules/dup");
    fs::create_dir_all(workspace.join("node_modules")).expect("create node_modules");
    pnpm_fs::symlink_dir(&workspace.join("dup-a"), &link).expect("link dup");
    let manifest =
        manifest_at(workspace, serde_json::json!({ "devDependencies": { "dup": "^1.0.0" } }));
    let project_manifests = [(workspace.to_path_buf(), &manifest)];
    let importers = [(".".to_string(), pnpm_lockfile::ProjectSnapshot::default())].into();
    let modules_dirs = modules_dirs(workspace, "node_modules");
    let catalogs = Catalogs::default();

    prune_manifest_link_deps(&PruneManifestLinkDeps {
        modules_dirs: &modules_dirs,
        project_manifests: &project_manifests,
        importers: Some(&importers),
        workspace_links: Some(WorkspaceLinks {
            packages: Some(&packages),
            workspace_dir: workspace,
            catalogs: &catalogs,
        }),
        previously_included: all_dependencies(),
        new_included: IncludedDependencies { dev_dependencies: false, ..all_dependencies() },
        prunable_importer_ids: None,
    })
    .expect("prune");

    assert!(!is_symlink_or_junction(&link).unwrap_or(false), "the dev link was kept");
}
