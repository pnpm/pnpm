use crate::install::lockfile_freshness::manifest::exclude_linked_dependencies;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};

#[test]
fn exclude_linked_dependencies_drops_link_deps_from_every_group() {
    let mut manifest = PackageManifest::from_value(
        std::path::PathBuf::from("package.json"),
        serde_json::json!({
            "dependencies": {
                "direct": "1.0.0",
                "linked": "link:../linked"
            },
            "devDependencies": {
                "declared-peer": "2.0.0",
                "linked-dev": "link:../dev"
            }
        }),
    );

    exclude_linked_dependencies(&mut manifest, None, None);
    assert_eq!(
        manifest
            .dependencies([DependencyGroup::Prod])
            .collect::<std::collections::BTreeMap<_, _>>(),
        std::collections::BTreeMap::from([("direct", "1.0.0")]),
    );
    assert_eq!(
        manifest
            .dependencies([DependencyGroup::Dev])
            .collect::<Vec<_>>(),
        vec![("declared-peer", "2.0.0")],
    );
}

#[test]
fn exclude_linked_dependencies_drops_matching_workspace_ranges() {
    let mut manifest = PackageManifest::from_value(
        std::path::PathBuf::from("package.json"),
        serde_json::json!({
            "dependencies": {
                "explicit-workspace": "workspace:^1.0.0",
                "linked": "^1.0.0",
                "registry": "^2.0.0",
                "catalog-linked": "catalog:",
                "catalog-registry": "catalog:"
            }
        }),
    );
    let workspace_version = std::collections::BTreeMap::from([(
        "1.1.0".to_string(),
        pnpm_resolving_resolver_base::WorkspacePackage {
            root_dir: std::path::PathBuf::from("linked"),
            manifest: serde_json::json!({ "name": "linked", "version": "1.1.0" }),
            duplicate_root_dirs: Vec::new(),
        },
    )]);
    let workspace_packages = pnpm_resolving_resolver_base::WorkspacePackages::from([
        ("explicit-workspace".to_string(), workspace_version.clone()),
        ("linked".to_string(), workspace_version.clone()),
        ("catalog-linked".to_string(), workspace_version.clone()),
        ("catalog-registry".to_string(), workspace_version),
    ]);

    let catalogs = pnpm_catalogs_types::Catalogs::from([(
        "default".to_string(),
        pnpm_catalogs_types::Catalog::from([
            ("catalog-linked".to_string(), "^1.0.0".to_string()),
            ("catalog-registry".to_string(), "^2.0.0".to_string()),
        ]),
    )]);
    exclude_linked_dependencies(
        &mut manifest,
        Some(crate::WorkspaceLinks {
            packages: Some(&workspace_packages),
            workspace_dir: std::path::Path::new("."),
            catalogs: &catalogs,
        }),
        None,
    );

    assert_eq!(
        manifest
            .dependencies([DependencyGroup::Prod])
            .collect::<std::collections::BTreeMap<_, _>>(),
        std::collections::BTreeMap::from([
            ("catalog-registry", "catalog:"),
            ("explicit-workspace", "workspace:^1.0.0"),
            ("registry", "^2.0.0"),
        ]),
    );
}

#[test]
fn exclude_linked_dependencies_keeps_registry_selected_workspace_ranges() {
    let mut manifest = PackageManifest::from_value(
        std::path::PathBuf::from("package.json"),
        serde_json::json!({ "dependencies": { "linked": "^1.0.0" } }),
    );
    let workspace_packages = pnpm_resolving_resolver_base::WorkspacePackages::from([(
        "linked".to_string(),
        std::collections::BTreeMap::from([(
            "1.0.0".to_string(),
            pnpm_resolving_resolver_base::WorkspacePackage {
                root_dir: std::path::PathBuf::from("linked"),
                manifest: serde_json::json!({ "name": "linked", "version": "1.0.0" }),
                duplicate_root_dirs: Vec::new(),
            },
        )]),
    )]);
    let mut dependencies = pnpm_lockfile::ResolvedDependencyMap::new();
    dependencies.insert(
        "linked".parse().unwrap(),
        pnpm_lockfile::ResolvedDependencySpec {
            specifier: "^1.0.0".to_string(),
            version: "1.5.0".parse().unwrap(),
        },
    );
    let importer = pnpm_lockfile::ProjectSnapshot {
        dependencies: Some(dependencies),
        ..pnpm_lockfile::ProjectSnapshot::default()
    };

    exclude_linked_dependencies(
        &mut manifest,
        Some(crate::WorkspaceLinks {
            packages: Some(&workspace_packages),
            workspace_dir: std::path::Path::new("."),
            catalogs: &pnpm_catalogs_types::Catalogs::new(),
        }),
        Some(&importer),
    );

    assert_eq!(
        manifest
            .dependencies([DependencyGroup::Prod])
            .collect::<Vec<_>>(),
        vec![("linked", "^1.0.0")],
    );
}
