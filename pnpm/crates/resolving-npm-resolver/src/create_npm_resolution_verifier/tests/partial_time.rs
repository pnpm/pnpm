//! Lockfile verification against a registry whose `time` map leaves some
//! versions undated.

use super::{
    super::create_npm_resolution_verifier,
    FAKE_INTEGRITY,
    ctx,
    default_opts,
    now_at,
    registry_resolution,
};
use pnpm_lockfile::PkgName;
use pnpm_resolving_resolver_base::{
    ResolutionVerification,
    ResolutionVerifier,
};
use pretty_assertions::assert_eq;

/// `1.0.0` carries an empty timestamp and `1.1.0` a real one.
fn partially_dated_packument() -> String {
    let manifest = |version: &str| {
        serde_json::json!({
            "name": "acme",
            "version": version,
            "dist": {
                "integrity": FAKE_INTEGRITY,
                "tarball": format!("https://registry/acme-{version}.tgz"),
            },
        })
    };
    serde_json::json!({
        "name": "acme",
        "dist-tags": { "latest": "1.1.0" },
        "time": { "1.0.0": "", "1.1.0": "2025-01-01T00:00:00.000Z" },
        "versions": { "1.0.0": manifest("1.0.0"), "1.1.0": manifest("1.1.0") },
    })
    .to_string()
}

async fn verify_pin(version: &str) -> ResolutionVerification {
    verify_pin_against(&partially_dated_packument(), version, None).await
}

async fn verify_pin_against(
    body: &str,
    version: &str,
    missing_time: Option<pnpm_lockfile::AgePolicyAction>,
) -> ResolutionVerification {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let head_mock = server
        .mock("HEAD", "/acme")
        .with_header("last-modified", "Mon, 01 Jan 2024 00:00:00 GMT")
        .expect(0)
        .create_async()
        .await;
    let _attestation_mock = server
        .mock("GET", format!("/-/npm/v1/attestations/acme@{version}").as_str())
        .with_status(404)
        .create_async()
        .await;
    let _registry_mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(body)
        .create_async()
        .await;
    let mut opts = default_opts(&registry);
    opts.release_age.minimum_minutes = Some(60 * 24);
    opts.metadata.ignore_missing_time_field = true;
    if missing_time == Some(pnpm_lockfile::AgePolicyAction::Error) {
        let planned = pnpm_resolving_resolver_base::PlannedCanonicalFetches::default();
        planned
            .set(std::collections::HashSet::from([("acme".to_string(), version.to_string(), None)]))
            .unwrap();
        opts.artifacts.canonical_fetches = Some(planned);
    }
    opts.registry_options_by_url = Some(std::collections::BTreeMap::from([(
        registry.clone(),
        pnpm_lockfile::RegistryOptions { missing_time, ..Default::default() },
    )]));
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), version),
    )
    .await;
    head_mock.assert_async().await;
    result
}

/// An empty timestamp is missing time, not an invalid date, so the opt-in
/// tolerates it as the picker does.
#[tokio::test]
async fn empty_timestamp_is_missing_time_under_the_opt_in() {
    assert_eq!(verify_pin("1.0.0").await, ResolutionVerification::Ok);
}

/// A partial map does not make an unlisted pin a registry that cannot date
/// its releases.
#[tokio::test]
async fn unlisted_pin_fails_on_a_partial_map_under_the_opt_in() {
    let result = verify_pin("1.2.0").await;

    let ResolutionVerification::Err { code, .. } = result else {
        panic!("expected Err, got {result:?}");
    };
    assert_eq!(code, "MINIMUM_RELEASE_AGE_VIOLATION");
}

/// A registry that sends no `time` field at all still does not vouch for a
/// pin it does not list.
#[tokio::test]
async fn unlisted_pin_fails_without_a_time_map_under_the_opt_in() {
    let mut body: serde_json::Value =
        serde_json::from_str(&partially_dated_packument()).expect("parse");
    body.as_object_mut()
        .expect("object")
        .remove("time");

    let result = verify_pin_against(&body.to_string(), "1.2.0", None).await;

    let ResolutionVerification::Err { code, .. } = result else {
        panic!("expected Err, got {result:?}");
    };
    assert_eq!(code, "MINIMUM_RELEASE_AGE_VIOLATION");
}

#[test]
fn cached_age_checks_require_both_version_time_rules() {
    let mut opts = default_opts("https://registry.example/");
    opts.release_age.minimum_minutes = Some(60 * 24);
    let verifier = create_npm_resolution_verifier(opts);
    assert!(verifier.can_trust_past_check(verifier.policy()));
    for key in ["partialPublishTimes", "versionTimeRequiredWhenStrict"] {
        let mut cached = verifier.policy().clone();
        cached.remove(key);
        assert!(!verifier.can_trust_past_check(&cached), "{key}");
    }
}

/// The verifier's trust history keeps a version whose trust fields do not
/// decode, so the check fails closed on it as it does on the full packument.
#[test]
fn trust_projection_fails_closed_on_an_undated_undecodable_version() {
    let body = serde_json::json!({
        "name": "acme",
        "dist-tags": {},
        "time": { "1.1.0": "2025-02-01T00:00:00.000Z" },
        "versions": {
            "1.0.0": { "dist": "not-an-object" },
            "1.1.0": {
                "name": "acme",
                "version": "1.1.0",
                "dist": { "integrity": FAKE_INTEGRITY, "tarball": "https://registry/acme-1.1.0.tgz" },
            },
        },
    });
    let meta: pnpm_registry::Package = serde_json::from_value(body).expect("deserialize");
    let projection =
        crate::create_npm_resolution_verifier::metadata_projection::project_trust_meta(&meta);

    let result =
        crate::fail_if_trust_downgraded(&projection, "1.1.0", &crate::TrustCheckOptions::default());

    assert!(
        matches!(result, Err(crate::TrustViolation::TrustCheckFailed { .. })),
        "got {result:?}",
    );
}

/// A version whose manifest lacks fields the trust check does not read
/// still projects its trust evidence.
#[test]
fn trust_projection_reads_trust_fields_of_an_incomplete_manifest() {
    let body = serde_json::json!({
        "name": "acme",
        "dist-tags": {},
        "time": {
            "1.0.0": "2025-01-01T00:00:00.000Z",
            "1.1.0": "2025-02-01T00:00:00.000Z",
        },
        "versions": {
            "1.0.0": { "dist": { "tarball": "https://registry/acme-1.0.0.tgz" } },
            "1.1.0": {
                "name": "acme",
                "version": "1.1.0",
                "dist": { "integrity": FAKE_INTEGRITY, "tarball": "https://registry/acme-1.1.0.tgz" },
            },
        },
    });
    let meta: pnpm_registry::Package = serde_json::from_value(body).expect("deserialize");
    let projection =
        crate::create_npm_resolution_verifier::metadata_projection::project_trust_meta(&meta);

    let result =
        crate::fail_if_trust_downgraded(&projection, "1.1.0", &crate::TrustCheckOptions::default());

    assert!(result.is_ok(), "got {result:?}");
}

#[tokio::test]
async fn registry_can_require_timestamps_when_the_global_policy_warns() {
    let mut body: serde_json::Value = serde_json::from_str(&partially_dated_packument()).unwrap();
    body["modified"] = "2024-01-01T00:00:00.000Z".into();
    let result =
        verify_pin_against(&body.to_string(), "1.0.0", Some(pnpm_lockfile::AgePolicyAction::Error))
            .await;
    let ResolutionVerification::Err { reason, .. } = result else {
        panic!("expected Err, got {result:?}");
    };
    assert!(reason.contains("missing publish time"), "{reason}");
}
