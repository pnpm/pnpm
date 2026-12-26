//! `minimumReleaseAge` against a registry whose `time` map leaves some
//! versions undated, in both the abbreviated and the full document.

use std::sync::Mutex;

use super::{
    super::{
        InMemoryPackageMetaCache,
        PickPackageContext,
        PickPackageError,
        pick_package,
        shared_packument_fetch_locker,
    },
    default_opts,
    parse_cutoff,
    range_spec,
};
use crate::PickPackageFromMetaError;
use pnpm_network::{
    AuthHeaders,
    RetryOpts,
    ThrottledClient,
};
use pretty_assertions::assert_eq;
use tempfile::TempDir;

static WARNINGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn record_warning(message: &str) {
    WARNINGS
        .lock()
        .expect("warnings lock")
        .push(message.to_string());
}

fn warnings_about(name: &str) -> Vec<String> {
    WARNINGS
        .lock()
        .expect("warnings lock")
        .iter()
        .filter(|message| message.contains(name))
        .cloned()
        .collect()
}

/// A packument whose `time` map dates only some of its versions.
fn packument(name: &str, latest: &str, versions: &[(&str, Option<&str>)]) -> String {
    let mut time = serde_json::Map::new();
    let mut manifests = serde_json::Map::new();
    for (version, published_at) in versions {
        if let Some(published_at) = published_at {
            time.insert((*version).to_string(), (*published_at).into());
        }
        manifests.insert(
            (*version).to_string(),
            serde_json::json!({
                "name": name,
                "version": version,
                "dist": {
                    "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
                    "tarball": format!("https://registry/{name}-{version}.tgz"),
                },
            }),
        );
    }
    serde_json::json!({
        "name": name,
        "dist-tags": { "latest": latest },
        "modified": "2025-01-15T00:00:00.000Z",
        "time": time,
        "versions": manifests,
    })
    .to_string()
}

/// Serve `body` for both the abbreviated and the full request, pick
/// `name@^1.0.0` with a 2025-01-01 cutoff, and return the result.
async fn pick_with_cutoff(
    name: &str,
    body: &str,
    ignore_missing_time_field: bool,
    missing_time: Option<pnpm_lockfile::AgePolicyAction>,
) -> Result<Option<String>, PickPackageError> {
    let mut server = mockito::Server::new_async().await;
    let _registry_mock = server
        .mock("GET", format!("/{name}").as_str())
        .with_status(200)
        .with_body(body)
        .create_async()
        .await;
    let cache_dir = TempDir::new().expect("tempdir");
    let registry = format!("{}/", server.url());
    let http_client = ThrottledClient::default();
    http_client.set_warning_handler(record_warning);
    let auth_headers = AuthHeaders::default();
    let meta_cache = InMemoryPackageMetaCache::default();
    let fetch_locker = shared_packument_fetch_locker();
    let registry_options = std::collections::BTreeMap::from([(
        registry.clone(),
        pnpm_lockfile::RegistryOptions { missing_time, ..Default::default() },
    )]);
    let ctx = PickPackageContext {
        pnpr_format: Some(crate::PnprFormatPolicy {
            registry_options: &registry_options,
            minimum_release_age: None,
        }),
        full_metadata: false,
        needs_full_metadata_for: None,
        filter_metadata: false,
        cache_policy: crate::MetadataCachePolicy {
            network: pnpm_resolving_resolver_base::NetworkPolicy::Online,
            ignore_missing_time_field,
        },
        store_view: None,
        metadata: crate::MetadataRequestContext {
            meta_cache: &meta_cache,
            fetch_locker: &fetch_locker,
            cache_dir: Some(cache_dir.path()),
            http: crate::MetadataHttpClient {
                http_client: &http_client,
                auth_headers: &auth_headers,
                retry_opts: RetryOpts::default(),
            },
        },
    };
    let mut opts = default_opts(&registry);
    opts.policy.published_by = Some(parse_cutoff("2025-01-01T00:00:00Z"));
    let result = pick_package(&ctx, &range_spec(name, "^1.0.0"), &opts).await?;
    Ok(result.picked_package.map(|picked| picked.version.to_string()))
}

/// An old undated version must not switch the age check off for the versions
/// the registry does date.
#[tokio::test]
async fn dated_versions_keep_the_age_check_when_an_old_version_is_undated() {
    for ignore_missing_time_field in [true, false] {
        let name = format!("undated-old-{ignore_missing_time_field}");
        let body = packument(
            &name,
            "1.2.0",
            &[
                ("1.0.0", None),
                ("1.1.0", Some("2024-06-01T00:00:00.000Z")),
                ("1.2.0", Some("2025-01-10T00:00:00.000Z")),
            ],
        );

        let picked = pick_with_cutoff(&name, &body, ignore_missing_time_field, None)
            .await
            .expect("ok");

        assert_eq!(
            picked.as_deref(),
            Some("1.1.0"),
            "ignore_missing_time_field={ignore_missing_time_field}",
        );
        assert_eq!(warnings_about(&name), Vec::<String>::new());
    }
}

#[tokio::test]
async fn picking_an_undated_version_warns_under_the_opt_in() {
    let name = "undated-newest-warns";
    let body =
        packument(name, "1.1.0", &[("1.0.0", Some("2024-06-01T00:00:00.000Z")), ("1.1.0", None)]);

    let picked = pick_with_cutoff(name, &body, true, None).await.expect("ok");

    assert_eq!(picked.as_deref(), Some("1.1.0"));
    assert_eq!(
        warnings_about(name),
        vec![format!(
            "The metadata of {name} has no publish time for version 1.1.0; skipping the minimumReleaseAge check."
        )],
    );
}

#[tokio::test]
async fn picking_an_undated_version_fails_without_the_opt_in() {
    let name = "undated-newest-fails";
    let body =
        packument(name, "1.1.0", &[("1.0.0", Some("2024-06-01T00:00:00.000Z")), ("1.1.0", None)]);

    let err = pick_with_cutoff(name, &body, false, None).await.expect_err("missing time");

    assert!(
        matches!(err, PickPackageError::Pick(PickPackageFromMetaError::MissingTime { .. }),),
        "got {err:?}",
    );
}

#[tokio::test]
async fn registry_missing_time_overrides_the_global_action_in_both_directions() {
    use pnpm_lockfile::AgePolicyAction;
    let name = "undated-with-override";
    let body = packument(name, "1.0.0", &[("1.0.0", None)]);
    let picked = pick_with_cutoff(name, &body, false, Some(AgePolicyAction::Warn))
        .await
        .unwrap();
    assert_eq!(picked.as_deref(), Some("1.0.0"));
    let error = pick_with_cutoff(name, &body, true, Some(AgePolicyAction::Error))
        .await
        .unwrap_err();
    assert!(matches!(error, PickPackageError::Pick(PickPackageFromMetaError::MissingTime { .. })));
}
