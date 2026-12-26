use super::build_resolver;
use crate::PickPackageError;
use pnpm_lockfile::LockfileResolution;
use pnpm_resolving_resolver_base::{
    CurrentPkg,
    NetworkPolicy,
    PkgResolutionId,
    ResolutionRefreshOptions,
    ResolveError,
    ResolveOptions,
    ResolveResult,
    Resolver,
    UpdateBehavior,
    WantedDependency,
};
use pretty_assertions::assert_eq;
use serde_json::json;
use std::sync::Arc;

const INTEGRITY: &str = "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==";

fn locked_resolution() -> LockfileResolution {
    LockfileResolution::Tarball(pnpm_lockfile::TarballResolution {
        tarball: "https://registry/acme-1.0.0.tgz".to_string(),
        integrity: Some(INTEGRITY.parse().unwrap()),
        revision: None,
        git_hosted: None,
        path: None,
    })
}

#[derive(Clone, Copy)]
struct Switches {
    locked_manifest_stands_in: bool,
    repick_current_version: bool,
}

const STANDS_IN: Switches =
    Switches { locked_manifest_stands_in: true, repick_current_version: false };

async fn resolve_offline(
    range: &str,
    locked_manifest: Option<serde_json::Value>,
    switches: Switches,
) -> Result<Option<ResolveResult>, ResolveError> {
    let (mut resolver, _tempdir) = build_resolver("https://registry/");
    resolver.cache_policy.network = NetworkPolicy::Offline;
    let wanted = WantedDependency {
        alias: Some("acme".to_string()),
        bare_specifier: Some(range.to_string()),
        ..WantedDependency::default()
    };
    let opts = ResolveOptions {
        refresh: ResolutionRefreshOptions {
            current_pkg: Some(CurrentPkg {
                id: PkgResolutionId::from("acme@1.0.0"),
                name: Some("acme".to_string()),
                version: Some("1.0.0".to_string()),
                resolution: locked_resolution(),
                published_at: None,
                manifest: locked_manifest.map(Arc::new),
            }),
            update: UpdateBehavior::Off,
            repick_current_version: switches.repick_current_version,
            ..Default::default()
        },
        locked_manifest_stands_in: switches.locked_manifest_stands_in,
        ..ResolveOptions::default()
    };
    resolver.resolve(&wanted, &opts).await
}

fn lacks_offline_metadata(outcome: Result<Option<ResolveResult>, ResolveError>) -> bool {
    let error = outcome.expect_err("the version must stay unresolved");
    matches!(error.downcast_ref(), Some(PickPackageError::NoOfflineMeta { .. }))
}

fn locked_manifest() -> serde_json::Value {
    json!({
        "name": "acme",
        "version": "1.0.0",
        "os": ["this-os-does-not-exist"],
        "dependencies": { "acme-dep": "2.0.0" },
        "peerDependencies": { "acme-peer": "*" },
    })
}

#[tokio::test]
async fn offline_locked_version_missing_from_the_store_resolves_from_the_lockfile() {
    let result = resolve_offline("^1.0.0", Some(locked_manifest()), STANDS_IN)
        .await
        .unwrap()
        .expect("should resolve the locked version");

    assert_eq!(result.id.as_str(), "acme@1.0.0");
    assert_eq!(result.resolution, locked_resolution());
    assert_eq!(result.package.manifest.as_deref(), Some(&locked_manifest()));
}

#[tokio::test]
async fn offline_locked_version_stays_unresolved_unless_its_manifest_stands_in() {
    let switches = Switches { locked_manifest_stands_in: false, ..STANDS_IN };
    assert!(lacks_offline_metadata(
        resolve_offline("^1.0.0", Some(locked_manifest()), switches).await
    ));
}

#[tokio::test]
async fn offline_reopened_version_missing_from_the_store_stays_unresolved() {
    let switches = Switches { repick_current_version: true, ..STANDS_IN };
    assert!(lacks_offline_metadata(
        resolve_offline("^1.0.0", Some(locked_manifest()), switches).await
    ));
}

#[tokio::test]
async fn offline_locked_version_without_a_recorded_manifest_stays_unresolved() {
    assert!(lacks_offline_metadata(resolve_offline("^1.0.0", None, STANDS_IN).await));
}

#[tokio::test]
async fn offline_locked_version_outside_the_wanted_range_stays_unresolved() {
    assert!(lacks_offline_metadata(
        resolve_offline("^2.0.0", Some(locked_manifest()), STANDS_IN).await
    ));
}
