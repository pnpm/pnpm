use super::try_fast_update_catalog_versions;
use pnpm_catalogs_types::Catalogs;
use pnpm_lockfile::{
    Lockfile,
    LockfileResolution,
    TarballResolution,
};
use pnpm_resolving_resolver_base::{
    LatestInfo,
    LatestQuery,
    PkgResolutionId,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    Resolver,
    WantedDependency,
};
use serde_json::{
    Value,
    json,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    sync::Arc,
};

struct StubResolver {
    manifest: Value,
}

impl Resolver for StubResolver {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        _opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        let name = wanted_dependency.alias.clone().expect("alias");
        let version = wanted_dependency.bare_specifier.clone().expect("version");
        let manifest = Arc::new(self.manifest.clone());
        Box::pin(async move {
            Ok(Some(ResolveResult {
                id: PkgResolutionId::from(format!("{name}@{version}")),
                resolution: LockfileResolution::Tarball(TarballResolution {
                    tarball: "https://registry.npmjs.org/target/-/target-2.0.0.tgz".to_string(),
                    integrity: Some("sha512-dGFyZ2V0LTI=".parse().expect("integrity")),
                    revision: None,
                    git_hosted: None,
                    path: None,
                }),
                resolved_via: "npm-registry".to_string(),
                normalized_bare_specifier: None,

                policy_violation: None,
                package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
                    name_ver: Some(format!("{name}@{version}").parse().expect("name and version")),
                    latest: Some(version),
                    published_at: None,
                    manifest: Some(manifest),
                    non_deprecated_alternative: None,
                },
                alias: Some(name),
            }))
        })
    }

    fn resolve_latest<'a>(
        &'a self,
        _query: &'a LatestQuery,
        _opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(async { Ok(Some(LatestInfo { latest_manifest: None, published_at: None })) })
    }
}

/// `target` is a direct dependency of the importer, reached only through
/// the default catalog.
fn lockfile() -> Lockfile {
    serde_json::from_value(json!({
        "lockfileVersion": "9.0",
        "catalogs": {
            "default": {
                "target": { "specifier": "1.0.0", "version": "1.0.0" }
            }
        },
        "importers": {
            ".": {
                "dependencies": {
                    "target": { "specifier": "catalog:", "version": "1.0.0" }
                }
            }
        },
        "packages": {
            "target@1.0.0": { "resolution": { "integrity": "sha512-target-1" } },
            "child@1.1.0": { "resolution": { "integrity": "sha512-child" } }
        },
        "snapshots": {
            "target@1.0.0": { "dependencies": { "child": "1.1.0" } },
            "child@1.1.0": {}
        }
    }))
    .expect("lockfile")
}

fn catalogs(specifier: &str) -> Catalogs {
    Catalogs::from([(
        "default".to_string(),
        BTreeMap::from([("target".to_string(), specifier.to_string())]),
    )])
}

fn manifest_requiring_child(range: &str) -> Value {
    json!({ "name": "target", "version": "2.0.0", "dependencies": { "child": range } })
}

async fn try_update(lockfile: &Lockfile, catalogs: &Catalogs, manifest: Value) -> Option<Lockfile> {
    let resolve_options = ResolveOptions::default();
    let registries =
        HashMap::from([("default".to_string(), "https://registry.npmjs.org/".to_string())]);
    let resolver = StubResolver { manifest };
    try_fast_update_catalog_versions(
        &crate::fast_update_overrides::RewriteContext {
            lockfile,
            resolver: &resolver,
            resolve_options: &resolve_options,
            manifest_hook: None,
            registries: &registries,
            registry_options_by_url: &std::collections::BTreeMap::new(),
            lockfile_include_tarball_url: false,
        },
        catalogs,
    )
    .await
}

fn snapshot_keys(lockfile: &Lockfile) -> Vec<String> {
    let mut keys: Vec<_> = lockfile.snapshots
        .as_ref()
        .expect("snapshots")
        .keys()
        .map(ToString::to_string)
        .collect();
    keys.sort();
    keys
}

#[tokio::test]
async fn replaces_the_catalog_version_when_the_locked_child_still_fits() {
    let updated = try_update(&lockfile(), &catalogs("2.0.0"), manifest_requiring_child("^1.0.0"))
        .await
        .expect("the locked child satisfies the new manifest");

    assert_eq!(
        snapshot_keys(&updated),
        vec!["child@1.1.0".to_string(), "target@2.0.0".to_string()],
    );
    let entry = &updated.catalogs.as_ref().expect("catalogs")["default"]["target"];
    assert_eq!((entry.specifier.as_str(), entry.version.as_str()), ("2.0.0", "2.0.0"));
    assert_eq!(
        updated.importers["."].dependencies.as_ref().expect("dependencies")
            [&"target".parse().expect("alias")]
            .version
            .to_string(),
        "2.0.0",
        "the importer follows the catalog to the new version",
    );
}

#[tokio::test]
async fn falls_back_when_the_locked_child_does_not_satisfy_the_new_version() {
    assert!(
        try_update(&lockfile(), &catalogs("2.0.0"), manifest_requiring_child("^2.0.0"))
            .await
            .is_none(),
        "resolving the new child is the resolver's job",
    );
}

#[tokio::test]
async fn falls_back_when_an_importer_depends_on_the_package_directly() {
    let mut lockfile = lockfile();
    lockfile.importers.insert(
        "pkg-a".to_string(),
        serde_json::from_value(json!({
            "dependencies": { "target": { "specifier": "1.0.0", "version": "1.0.0" } }
        }))
        .expect("importer"),
    );

    assert!(
        try_update(&lockfile, &catalogs("2.0.0"), manifest_requiring_child("^1.0.0"))
            .await
            .is_none(),
        "that importer pinned the old version, so the graph would need both",
    );
}

#[tokio::test]
async fn falls_back_when_a_package_depends_on_the_catalog_package() {
    let mut lockfile = lockfile();
    lockfile.snapshots
        .as_mut()
        .expect("snapshots")
        .insert(
            "parent@1.0.0".parse().expect("snapshot key"),
            serde_json::from_value(json!({ "dependencies": { "target": "1.0.0" } }))
                .expect("snapshot"),
        );

    assert!(
        try_update(&lockfile, &catalogs("2.0.0"), manifest_requiring_child("^1.0.0"))
            .await
            .is_none(),
        "the transitive dependent keeps the old version, so both would be needed",
    );
}

#[tokio::test]
async fn falls_back_when_a_catalog_reference_has_no_recorded_entry() {
    let mut subject = lockfile();
    subject.importers.insert(
        "pkg-a".to_string(),
        serde_json::from_value(json!({
            "specifiers": { "other": "catalog:" },
            "dependencies": { "other": { "specifier": "catalog:", "version": "1.0.0" } }
        }))
        .expect("importer"),
    );

    assert!(
        try_update(&subject, &catalogs("2.0.0"), manifest_requiring_child("^1.0.0"))
            .await
            .is_none(),
        "that importer's catalog entry was never recorded, so the graph is incomplete",
    );
}

#[tokio::test]
async fn falls_back_when_two_catalogs_move_the_same_alias() {
    let mut subject = lockfile();
    subject.catalogs
        .as_mut()
        .expect("catalogs")
        .insert(
            "other".to_string(),
            serde_json::from_value(json!({
                "target": { "specifier": "1.0.0", "version": "1.0.0" }
            }))
            .expect("catalog"),
        );
    let catalogs = Catalogs::from([
        ("default".to_string(), BTreeMap::from([("target".to_string(), "2.0.0".to_string())])),
        ("other".to_string(), BTreeMap::from([("target".to_string(), "3.0.0".to_string())])),
    ]);

    assert!(
        try_update(&subject, &catalogs, manifest_requiring_child("^1.0.0"))
            .await
            .is_none(),
        "no single catalog is the sole reference once both name it",
    );
}

#[tokio::test]
async fn absorbs_a_range_only_entry_alongside_an_exact_move() {
    let mut subject = lockfile();
    subject.catalogs
        .as_mut()
        .expect("catalogs")
        .get_mut("default")
        .expect("default")
        .insert(
            "child".to_string(),
            serde_json::from_value(json!({ "specifier": "1.1.0", "version": "1.1.0" }))
                .expect("catalog entry"),
        );
    let catalogs = Catalogs::from([(
        "default".to_string(),
        BTreeMap::from([
            ("target".to_string(), "2.0.0".to_string()),
            ("child".to_string(), "^1.1.0".to_string()),
        ]),
    )]);

    let updated = try_update(&subject, &catalogs, manifest_requiring_child("^1.0.0"))
        .await
        .expect("the range-only entry rides along with the exact move");

    let recorded = &updated.catalogs.as_ref().expect("catalogs")["default"];
    assert_eq!(
        (recorded["child"].specifier.as_str(), recorded["child"].version.as_str()),
        ("^1.1.0", "1.1.0"),
    );
    assert_eq!(recorded["target"].version.as_str(), "2.0.0");
}

#[tokio::test]
async fn declines_a_range_the_locked_version_still_satisfies() {
    assert!(
        try_update(&lockfile(), &catalogs("^1.0.0"), manifest_requiring_child("^1.0.0"))
            .await
            .is_none(),
        "that change rewrites nothing and belongs to the range-only path",
    );
}

struct MultiPackageStubResolver;

impl Resolver for MultiPackageStubResolver {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        _opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        let name = wanted_dependency.alias.clone().expect("alias");
        let version = wanted_dependency.bare_specifier.clone().expect("version");
        let manifest = Arc::new(json!({ "name": name, "version": version }));
        Box::pin(async move {
            Ok(Some(ResolveResult {
                id: PkgResolutionId::from(format!("{name}@{version}")),
                resolution: LockfileResolution::Tarball(TarballResolution {
                    tarball: format!("https://registry.npmjs.org/{name}/-/{name}-{version}.tgz"),
                    integrity: Some("sha512-dGFyZ2V0LTI=".parse().expect("integrity")),
                    revision: None,
                    git_hosted: None,
                    path: None,
                }),
                resolved_via: "npm-registry".to_string(),
                normalized_bare_specifier: None,
                policy_violation: None,
                package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
                    name_ver: Some(format!("{name}@{version}").parse().expect("name and version")),
                    latest: Some(version),
                    published_at: None,
                    manifest: Some(manifest),
                    non_deprecated_alternative: None,
                },
                alias: Some(name),
            }))
        })
    }

    fn resolve_latest<'a>(
        &'a self,
        _query: &'a LatestQuery,
        _opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(async { Ok(Some(LatestInfo { latest_manifest: None, published_at: None })) })
    }
}

async fn try_update_multi(lockfile: &Lockfile, catalogs: &Catalogs) -> Option<Lockfile> {
    let resolve_options = ResolveOptions::default();
    let registries =
        HashMap::from([("default".to_string(), "https://registry.npmjs.org/".to_string())]);
    try_fast_update_catalog_versions(
        &crate::fast_update_overrides::RewriteContext {
            lockfile,
            resolver: &MultiPackageStubResolver,
            resolve_options: &resolve_options,
            manifest_hook: None,
            registries: &registries,
            registry_options_by_url: &std::collections::BTreeMap::new(),
            lockfile_include_tarball_url: false,
        },
        catalogs,
    )
    .await
}

fn multi_importer_catalog_lockfile() -> Lockfile {
    use pnpm_lockfile::{
        ImporterDepVersion,
        PackageMetadata,
        ResolvedCatalogEntry,
        ResolvedDependencySpec,
        SnapshotEntry,
    };
    let mut subject: Lockfile =
        serde_saphyr::from_str("lockfileVersion: '9.0'\nimporters: {}").expect("lockfile");
    let mut packages = HashMap::new();
    let mut snapshots = HashMap::new();
    for pkg in ["@scope/cat-a", "cat-b", "cat-c", "extra-0", "extra-1"] {
        let key: pnpm_lockfile::PackageKey = format!("{pkg}@1.0.0").parse().expect("key");
        packages.insert(
            key.clone(),
            serde_json::from_value::<PackageMetadata>(json!({
                "resolution": { "integrity": "sha512-locked" }
            }))
            .expect("meta"),
        );
        snapshots.insert(key, SnapshotEntry::default());
    }
    for index in 0..12usize {
        let default_spec = if index % 2 == 0 { "catalog:" } else { "catalog:default" };
        let deps = HashMap::from([
            (
                "@scope/cat-a".parse().expect("alias"),
                ResolvedDependencySpec {
                    specifier: default_spec.to_string(),
                    version: ImporterDepVersion::Regular("1.0.0".parse().expect("ver")),
                },
            ),
            (
                "cat-b".parse().expect("alias"),
                ResolvedDependencySpec {
                    specifier: default_spec.to_string(),
                    version: ImporterDepVersion::Regular("1.0.0".parse().expect("ver")),
                },
            ),
        ]);
        let dev_deps = HashMap::from([(
            "cat-c".parse().expect("alias"),
            ResolvedDependencySpec {
                specifier: "catalog:tooling".to_string(),
                version: ImporterDepVersion::Regular("1.0.0".parse().expect("ver")),
            },
        )]);
        subject.importers.insert(
            format!("packages/pkg-{index}"),
            pnpm_lockfile::ProjectSnapshot {
                dependencies: Some(deps),
                dev_dependencies: Some(dev_deps),
                ..Default::default()
            },
        );
    }
    subject.catalogs = Some(BTreeMap::from([
        (
            "default".to_string(),
            BTreeMap::from([
                (
                    "@scope/cat-a".to_string(),
                    ResolvedCatalogEntry {
                        specifier: "1.0.0".to_string(),
                        version: "1.0.0".to_string(),
                    },
                ),
                (
                    "cat-b".to_string(),
                    ResolvedCatalogEntry {
                        specifier: "1.0.0".to_string(),
                        version: "1.0.0".to_string(),
                    },
                ),
            ]),
        ),
        (
            "tooling".to_string(),
            BTreeMap::from([(
                "cat-c".to_string(),
                ResolvedCatalogEntry {
                    specifier: "1.0.0".to_string(),
                    version: "1.0.0".to_string(),
                },
            )]),
        ),
    ]));
    subject.packages = Some(packages);
    subject.snapshots = Some(snapshots);
    subject
}

#[tokio::test]
async fn bumps_multiple_catalog_entries_across_many_importers_and_snapshots() {
    let subject = multi_importer_catalog_lockfile();
    let catalogs = Catalogs::from([
        (
            "default".to_string(),
            BTreeMap::from([
                ("@scope/cat-a".to_string(), "2.0.0".to_string()),
                ("cat-b".to_string(), "2.0.0".to_string()),
            ]),
        ),
        ("tooling".to_string(), BTreeMap::from([("cat-c".to_string(), "2.0.0".to_string())])),
    ]);

    let updated = try_update_multi(&subject, &catalogs).await
        .expect("all bumped catalog entries are sole references across importers and snapshots");

    let recorded = updated.catalogs.as_ref().expect("catalogs");
    assert_eq!(recorded["default"]["@scope/cat-a"].version, "2.0.0");
    assert_eq!(recorded["default"]["cat-b"].version, "2.0.0");
    assert_eq!(recorded["tooling"]["cat-c"].version, "2.0.0");
    for index in 0..12usize {
        let importer = &updated.importers[&format!("packages/pkg-{index}")];
        assert_eq!(
            importer.dependencies.as_ref().expect("deps")[&"@scope/cat-a".parse().expect("alias")]
                .version
                .to_string(),
            "2.0.0",
        );
        assert_eq!(
            importer.dev_dependencies.as_ref().expect("devDeps")[&"cat-c".parse().expect("alias")]
                .version
                .to_string(),
            "2.0.0",
        );
    }
}

#[tokio::test]
async fn falls_back_when_any_bumped_entry_transitions_away_from_sole_reference() {
    let catalogs = Catalogs::from([
        (
            "default".to_string(),
            BTreeMap::from([
                ("@scope/cat-a".to_string(), "2.0.0".to_string()),
                ("cat-b".to_string(), "2.0.0".to_string()),
            ]),
        ),
        ("tooling".to_string(), BTreeMap::from([("cat-c".to_string(), "2.0.0".to_string())])),
    ]);

    let mut with_direct_importer = multi_importer_catalog_lockfile();
    with_direct_importer.importers
        .get_mut("packages/pkg-11")
        .expect("importer")
        .dependencies
        .as_mut()
        .expect("deps")
        .get_mut(&"cat-b".parse().expect("alias"))
        .expect("cat-b")
        .specifier = "1.0.0".to_string();
    assert!(
        try_update_multi(&with_direct_importer, &catalogs).await.is_none(),
        "a direct importer dependency on cat-b disqualifies fast update",
    );

    let mut with_snapshot_dep = multi_importer_catalog_lockfile();
    with_snapshot_dep.snapshots
        .as_mut()
        .expect("snapshots")
        .insert(
            "extra-0@1.0.0".parse().expect("key"),
            serde_json::from_value(json!({ "optionalDependencies": { "cat-c": "1.0.0" } }))
                .expect("snapshot"),
        );
    assert!(
        try_update_multi(&with_snapshot_dep, &catalogs).await.is_none(),
        "a snapshot optionalDependency on cat-c disqualifies fast update",
    );
}
