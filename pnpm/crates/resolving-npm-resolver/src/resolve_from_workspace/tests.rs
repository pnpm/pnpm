//! Unit tests for [`try_resolve_from_workspace`]. The upstream tests
//! exercise this via the full `resolveNpm` flow; pacquet's tests
//! invoke the helper directly with a hand-built
//! [`WorkspacePackages`] map.

use std::{
    collections::BTreeMap,
    path::Path,
};

use pnpm_lockfile::LockfileResolution;
use pnpm_resolving_resolver_base::{
    WantedDependency,
    WorkspacePackage,
    WorkspacePackages,
    WorkspacePackagesByVersion,
};
use serde_json::json;

use super::{
    ResolveFromWorkspaceError,
    ResolveFromWorkspaceOptions,
    SavedSpecifierOptions,
    split_outside_publish_directory,
    try_resolve_from_workspace,
};

fn build_packages() -> WorkspacePackages {
    let mut foo: WorkspacePackagesByVersion = BTreeMap::new();
    foo.insert(
        "1.0.0".to_string(),
        WorkspacePackage {
            root_dir: Path::new("/repo/packages/foo").to_path_buf(),
            manifest: json!({ "name": "foo", "version": "1.0.0" }),
            duplicates: Vec::new(),
        },
    );
    foo.insert(
        "2.0.0".to_string(),
        WorkspacePackage {
            root_dir: Path::new("/repo/packages/foo-2").to_path_buf(),
            manifest: json!({ "name": "foo", "version": "2.0.0" }),
            duplicates: Vec::new(),
        },
    );

    let mut bar: WorkspacePackagesByVersion = BTreeMap::new();
    bar.insert(
        "0.1.2".to_string(),
        WorkspacePackage {
            root_dir: Path::new("/repo/packages/bar").to_path_buf(),
            manifest: json!({ "name": "bar", "version": "0.1.2" }),
            duplicates: Vec::new(),
        },
    );

    let mut meta: WorkspacePackagesByVersion = BTreeMap::new();
    meta.insert(
        "0.5.6-next.3+f60facc".to_string(),
        WorkspacePackage {
            root_dir: Path::new("/repo/packages/meta").to_path_buf(),
            manifest: json!({ "name": "meta", "version": "0.5.6-next.3+f60facc" }),
            duplicates: Vec::new(),
        },
    );

    let mut packages: WorkspacePackages = BTreeMap::new();
    packages.insert("foo".to_string(), foo);
    packages.insert("bar".to_string(), bar);
    packages.insert("meta".to_string(), meta);
    packages
}

fn opts(packages: &WorkspacePackages) -> ResolveFromWorkspaceOptions<'_> {
    ResolveFromWorkspaceOptions {
        project_dir: Path::new("/repo/packages/consumer"),
        lockfile_dir: Path::new("/repo"),
        registry: "https://registry.npmjs.org/",
        default_tag: "latest",
        workspace_packages: Some(packages),
        inject_workspace_packages: false,
        saved_specifier: SavedSpecifierOptions::default(),
    }
}

fn wanted(alias: &str, bare: &str) -> WantedDependency {
    WantedDependency {
        alias: Some(alias.to_string()),
        bare_specifier: Some(bare.to_string()),
        ..WantedDependency::default()
    }
}

#[test]
fn non_workspace_spec_returns_none() {
    let packages = build_packages();
    let opts = opts(&packages);
    let result = try_resolve_from_workspace(&wanted("foo", "^1.0.0"), &opts).expect("ok").is_none();
    assert!(result);
}

#[test]
fn workspace_path_form_defers_to_local_resolver() {
    let packages = build_packages();
    let opts = opts(&packages);
    let result = try_resolve_from_workspace(&wanted("foo", "workspace:../foo"), &opts).expect("ok");
    assert!(result.is_none());
}

#[test]
fn workspace_star_resolves_to_link_against_highest_version() {
    let packages = build_packages();
    let opts = opts(&packages);
    let result = try_resolve_from_workspace(&wanted("foo", "workspace:*"), &opts)
        .expect("ok")
        .expect("some");
    assert_eq!(result.id.as_str(), "link:../foo-2");
    assert_eq!(result.resolved_via, "workspace");
    match &result.resolution {
        LockfileResolution::Directory(dir) => assert_eq!(dir.directory, "../foo-2"),
        other => panic!("expected directory resolution, got {other:?}"),
    }
    assert_eq!(result.alias.as_deref(), Some("foo"));
}

#[test]
fn workspace_self_dependency_renders_as_bare_link() {
    let mut versions: WorkspacePackagesByVersion = BTreeMap::new();
    versions.insert(
        "1.0.0".to_string(),
        WorkspacePackage {
            root_dir: Path::new("/repo/packages/self").to_path_buf(),
            manifest: json!({ "name": "self", "version": "1.0.0" }),
            duplicates: Vec::new(),
        },
    );
    let mut packages: WorkspacePackages = BTreeMap::new();
    packages.insert("self".to_string(), versions);

    let opts = ResolveFromWorkspaceOptions {
        project_dir: Path::new("/repo/packages/self"),
        lockfile_dir: Path::new("/repo"),
        registry: "https://registry.npmjs.org/",
        default_tag: "latest",
        workspace_packages: Some(&packages),
        inject_workspace_packages: false,
        saved_specifier: SavedSpecifierOptions::default(),
    };
    let result = try_resolve_from_workspace(&wanted("self", "workspace:*"), &opts)
        .expect("ok")
        .expect("some");
    assert_eq!(result.id.as_str(), "link:");
}

#[test]
fn workspace_caret_range_picks_lower_when_pinned_range_excludes_higher() {
    let packages = build_packages();
    let opts = opts(&packages);
    let result = try_resolve_from_workspace(&wanted("foo", "workspace:^1.0.0"), &opts)
        .expect("ok")
        .expect("some");
    assert_eq!(result.id.as_str(), "link:../foo");
}

#[test]
fn workspace_exact_version_picks_that_entry() {
    let packages = build_packages();
    let opts = opts(&packages);
    let result = try_resolve_from_workspace(&wanted("bar", "workspace:0.1.2"), &opts)
        .expect("ok")
        .expect("some");
    assert_eq!(result.id.as_str(), "link:../bar");
}

#[test]
fn workspace_build_metadata_resolution() {
    let packages = build_packages();
    let opts = opts(&packages);
    for specifier in [
        "workspace:0.5.6-next.3+f60facc",
        "workspace:0.5.6-next.3",
        "workspace:^0.5.6-next.3+f60facc",
        "workspace:^0.5.6-next.3",
        "workspace:~0.5.6-next.3+f60facc",
        "workspace:*",
    ] {
        let result = try_resolve_from_workspace(&wanted("meta", specifier), &opts)
            .expect("ok")
            .unwrap_or_else(|| panic!("expected Some for {specifier}"));
        assert_eq!(result.id.as_str(), "link:../meta", "specifier: {specifier}");
    }
}

#[test]
fn aliased_workspace_form_routes_through_package_name() {
    let packages = build_packages();
    let opts = opts(&packages);
    let result = try_resolve_from_workspace(&wanted("bar", "workspace:foo@^1.0.0"), &opts)
        .expect("ok")
        .expect("some");
    assert_eq!(result.id.as_str(), "link:../foo");
    assert_eq!(result.alias.as_deref(), Some("bar"));
}

#[test]
fn missing_workspace_package_surfaces_pnpm_error_code() {
    let packages = build_packages();
    let opts = opts(&packages);
    let err = try_resolve_from_workspace(&wanted("missing", "workspace:*"), &opts).unwrap_err();
    assert!(matches!(
        err,
        ResolveFromWorkspaceError::WorkspacePkgNotFound { ref name, .. } if name == "missing",
    ),);
}

#[test]
fn no_matching_version_surfaces_pnpm_error_code() {
    let packages = build_packages();
    let opts = opts(&packages);
    let err = try_resolve_from_workspace(&wanted("foo", "workspace:^99.0.0"), &opts).unwrap_err();
    assert!(matches!(err, ResolveFromWorkspaceError::NoMatchingVersionInsideWorkspace { .. }));
}

#[test]
fn no_matching_version_available_versions_deterministic_ordering() {
    let mut entries: WorkspacePackagesByVersion = BTreeMap::new();
    entries.insert(
        "1.0.0+B".to_string(),
        WorkspacePackage {
            root_dir: Path::new("/repo/packages/b").to_path_buf(),
            manifest: json!({ "name": "cased", "version": "1.0.0+B" }),
            duplicates: Vec::new(),
        },
    );
    entries.insert(
        "1.0.0+a".to_string(),
        WorkspacePackage {
            root_dir: Path::new("/repo/packages/a").to_path_buf(),
            manifest: json!({ "name": "cased", "version": "1.0.0+a" }),
            duplicates: Vec::new(),
        },
    );
    let mut packages: WorkspacePackages = BTreeMap::new();
    packages.insert("cased".to_string(), entries);

    let opts = opts(&packages);
    let err = try_resolve_from_workspace(&wanted("cased", "workspace:^2.0.0"), &opts).unwrap_err();
    match err {
        ResolveFromWorkspaceError::NoMatchingVersionInsideWorkspace { available, .. } => {
            assert_eq!(available, ". Available versions: 1.0.0+a, 1.0.0+B");
        }
        other => panic!("expected NoMatchingVersionInsideWorkspace, got {other:?}"),
    }
}

#[test]
fn no_matching_version_lists_semver_versions_before_non_semver_ones() {
    let mut entries: WorkspacePackagesByVersion = BTreeMap::new();
    for version in ["10.0.0", "100", "2.0.0", "3", "\u{E000}", "𐀀"] {
        entries.insert(
            version.to_string(),
            WorkspacePackage {
                root_dir: Path::new("/repo/packages").join(version),
                manifest: json!({ "name": "mixed", "version": version }),
                duplicates: Vec::new(),
            },
        );
    }
    let mut packages: WorkspacePackages = BTreeMap::new();
    packages.insert("mixed".to_string(), entries);

    let opts = opts(&packages);
    let err = try_resolve_from_workspace(&wanted("mixed", "workspace:^50.0.0"), &opts).unwrap_err();
    match err {
        ResolveFromWorkspaceError::NoMatchingVersionInsideWorkspace { available, .. } => {
            assert_eq!(available, ". Available versions: 10.0.0, 2.0.0, \u{E000}, 𐀀, 3, 100");
        }
        other => panic!("expected NoMatchingVersionInsideWorkspace, got {other:?}"),
    }
}

#[test]
fn workspace_packages_unset_surfaces_error() {
    let packages = build_packages();
    let mut opts = opts(&packages);
    opts.workspace_packages = None;
    let err = try_resolve_from_workspace(&wanted("foo", "workspace:*"), &opts).unwrap_err();
    assert!(matches!(err, ResolveFromWorkspaceError::WorkspacePackagesNotLoaded));
}

#[test]
fn inject_workspace_packages_writes_file_resolution() {
    let packages = build_packages();
    let mut opts = opts(&packages);
    opts.inject_workspace_packages = true;
    let result = try_resolve_from_workspace(&wanted("foo", "workspace:*"), &opts)
        .expect("ok")
        .expect("some");
    assert_eq!(result.id.as_str(), "file:packages/foo-2");
    match &result.resolution {
        LockfileResolution::Directory(dir) => assert_eq!(dir.directory, "packages/foo-2"),
        other => panic!("expected directory resolution, got {other:?}"),
    }
}

#[test]
fn publish_config_directory_overrides_root_when_link_directory_is_unset() {
    let mut packages: WorkspacePackages = BTreeMap::new();
    let mut entries: WorkspacePackagesByVersion = BTreeMap::new();
    entries.insert(
        "1.0.0".to_string(),
        WorkspacePackage {
            root_dir: Path::new("/repo/packages/foo").to_path_buf(),
            manifest: json!({
                "name": "foo",
                "version": "1.0.0",
                "publishConfig": { "directory": "dist" },
            }),
            duplicates: Vec::new(),
        },
    );
    packages.insert("foo".to_string(), entries);

    let opts = ResolveFromWorkspaceOptions {
        project_dir: Path::new("/repo/packages/consumer"),
        lockfile_dir: Path::new("/repo"),
        registry: "https://registry.npmjs.org/",
        default_tag: "latest",
        workspace_packages: Some(&packages),
        inject_workspace_packages: false,
        saved_specifier: SavedSpecifierOptions::default(),
    };

    let result = try_resolve_from_workspace(&wanted("foo", "workspace:*"), &opts)
        .expect("ok")
        .expect("some");
    assert_eq!(result.id.as_str(), "link:../foo/dist");
}

#[test]
fn publish_config_link_directory_false_keeps_root() {
    let mut packages: WorkspacePackages = BTreeMap::new();
    let mut entries: WorkspacePackagesByVersion = BTreeMap::new();
    entries.insert(
        "1.0.0".to_string(),
        WorkspacePackage {
            root_dir: Path::new("/repo/packages/foo").to_path_buf(),
            manifest: json!({
                "name": "foo",
                "version": "1.0.0",
                "publishConfig": { "directory": "dist", "linkDirectory": false },
            }),
            duplicates: Vec::new(),
        },
    );
    packages.insert("foo".to_string(), entries);

    let opts = ResolveFromWorkspaceOptions {
        project_dir: Path::new("/repo/packages/consumer"),
        lockfile_dir: Path::new("/repo"),
        registry: "https://registry.npmjs.org/",
        default_tag: "latest",
        workspace_packages: Some(&packages),
        inject_workspace_packages: false,
        saved_specifier: SavedSpecifierOptions::default(),
    };

    let result = try_resolve_from_workspace(&wanted("foo", "workspace:*"), &opts)
        .expect("ok")
        .expect("some");
    assert_eq!(result.id.as_str(), "link:../foo");
}

#[test]
fn calc_specifier_honors_requested_exact_add_while_update_preserves_operator() {
    use pnpm_resolving_resolver_base::SaveWorkspaceProtocol;

    let packages = build_packages();

    let mut add_opts = opts(&packages);
    add_opts.saved_specifier = SavedSpecifierOptions {
        calc_specifier: true,
        range_spec_style: None,
        save_workspace_protocol: SaveWorkspaceProtocol::On,
        is_update: false,
    };
    let add_dep = WantedDependency {
        alias: Some("foo".to_string()),
        bare_specifier: Some("workspace:1.0.0".to_string()),
        prev_specifier: Some("workspace:^0.5.0".to_string()),
        ..Default::default()
    };
    let add_result = try_resolve_from_workspace(&add_dep, &add_opts).expect("ok").expect("some");
    assert_eq!(add_result.normalized_bare_specifier.as_deref(), Some("workspace:1.0.0"));

    let mut update_opts = opts(&packages);
    update_opts.saved_specifier = SavedSpecifierOptions {
        calc_specifier: true,
        range_spec_style: None,
        save_workspace_protocol: SaveWorkspaceProtocol::On,
        is_update: true,
    };
    let update_dep = WantedDependency {
        alias: Some("foo".to_string()),
        bare_specifier: Some("workspace:1.0.0".to_string()),
        prev_specifier: Some("workspace:^0.5.0".to_string()),
        ..Default::default()
    };
    let update_result =
        try_resolve_from_workspace(&update_dep, &update_opts).expect("ok").expect("some");
    assert_eq!(update_result.normalized_bare_specifier.as_deref(), Some("workspace:^1.0.0"));
}

#[test]
fn workspace_pick_shared_by_two_projects_is_ambiguous() {
    let mut packages = build_packages();
    packages
        .get_mut("foo")
        .expect("foo is in the workspace")
        .get_mut("2.0.0")
        .expect("foo@2.0.0 is in the workspace")
        .duplicates
        .push(WorkspacePackage {
            root_dir: Path::new("/repo/packages/foo-copy").to_path_buf(),
            manifest: json!({ "name": "foo", "version": "2.0.0" }),
            duplicates: Vec::new(),
        });
    let opts = opts(&packages);

    let err = try_resolve_from_workspace(&wanted("foo", "workspace:*"), &opts)
        .expect_err("two projects answer to foo@2.0.0");
    match err {
        ResolveFromWorkspaceError::AmbiguousWorkspacePackage { dependency, root_dirs, .. } => {
            assert_eq!(dependency, "foo@workspace:*");
            assert_eq!(
                root_dirs,
                format!(
                    "{}, {}",
                    Path::new("/repo/packages/foo-2").display(),
                    Path::new("/repo/packages/foo-copy").display(),
                ),
            );
        }
        other => panic!("expected AmbiguousWorkspacePackage, got {other:?}"),
    }

    let result = try_resolve_from_workspace(&wanted("foo", "workspace:1.0.0"), &opts)
        .expect("foo@1.0.0 has one project")
        .expect("some");
    assert_eq!(result.id.as_str(), "link:../foo");
}

#[test]
fn a_recorded_directory_splits_where_it_leaves_the_project() {
    for (recorded, expected) in [
        ("packages/a/../b", Some(("packages/a", "../b"))),
        ("packages/a/../../dist/a", Some(("packages/a", "../../dist/a"))),
        ("../a/../b", Some(("../a", "../b"))),
        ("packages/a/..", Some(("packages/a", ".."))),
        ("packages/a/dist", None),
        ("packages/..a/b", None),
        ("../../b", None),
        ("", None),
    ] {
        assert_eq!(split_outside_publish_directory(recorded), expected, "{recorded}");
    }
}
