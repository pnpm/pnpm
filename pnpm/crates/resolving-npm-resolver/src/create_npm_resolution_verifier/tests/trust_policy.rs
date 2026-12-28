use std::{
    collections::BTreeMap,
    time::Duration,
};

use super::{
    super::create_npm_resolution_verifier,
    ctx,
    default_opts,
    now_at,
    registry_resolution,
    stable_trust_packument,
    time_free_trust_packument,
    trust_downgrade_packument,
};
use pnpm_lockfile::{
    AgePolicyAction,
    PkgName,
    RegistryOptions,
};
use pnpm_network::RetryOpts;
use pnpm_resolving_resolver_base::{
    ResolutionVerification,
    ResolutionVerifier,
    TrustPolicy,
};
use pnpm_version_policy::create_package_version_policy;
use pretty_assertions::assert_eq;

/// `trust_policy = Off` keeps the trust check inactive (same tripwire
/// rationale as the age-check test above).
#[tokio::test]
async fn trust_off_keeps_trust_check_inactive() {
    let mut opts = default_opts("http://nonexistent.example.invalid/");
    opts.trust.policy = Some(TrustPolicy::Off);
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), "1.0.0"),
    )
    .await;
    assert_eq!(result, ResolutionVerification::Ok);
}

#[tokio::test]
async fn trust_downgrade_publisher_to_provenance_fails() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let _full_mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(trust_downgrade_packument("acme").to_string())
        .expect(1)
        .create_async()
        .await;
    let mut opts = default_opts(&registry);
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), "1.1.0"),
    )
    .await;
    let ResolutionVerification::Err { code, reason } = result else {
        panic!("expected Err, got {result:?}");
    };
    assert_eq!(code, "TRUST_DOWNGRADE");
    assert!(reason.contains("trust downgrade"), "got reason: {reason}");
}

#[tokio::test]
async fn trust_downgrade_pass_when_no_weaker_evidence() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let _full_mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(stable_trust_packument("acme").to_string())
        .expect(1)
        .create_async()
        .await;
    let mut opts = default_opts(&registry);
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), "1.1.0"),
    )
    .await;
    assert_eq!(result, ResolutionVerification::Ok);
}

#[tokio::test]
async fn trust_time_free_packument_fails_closed_by_default() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let _full_mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(time_free_trust_packument("acme").to_string())
        .expect(1)
        .create_async()
        .await;
    let mut opts = default_opts(&registry);
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), "1.1.0"),
    )
    .await;
    let ResolutionVerification::Err { code, reason } = result else {
        panic!("expected Err, got {result:?}");
    };
    assert_eq!(code, "TRUST_DOWNGRADE");
    assert!(reason.contains(r#"missing the "time" field"#), "got reason: {reason}");
}

/// The same registry deficiency the age check already tolerates under
/// this opt-in: with no `time` map there is no publish order for the
/// downgrade walk to read, so the verifier passes the entry rather than
/// locking the user out of a registry that never serves the field.
#[tokio::test]
async fn trust_time_free_packument_passes_when_ignored() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let _full_mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(time_free_trust_packument("acme").to_string())
        .expect(1)
        .create_async()
        .await;
    let mut opts = default_opts(&registry);
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.metadata.ignore_missing_time_field = true;
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), "1.1.0"),
    )
    .await;
    assert_eq!(result, ResolutionVerification::Ok);
}

#[tokio::test]
async fn trust_check_follows_the_registry_missing_time() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let _full_mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(time_free_trust_packument("acme").to_string())
        .create_async()
        .await;

    for (action, ignored_by_default) in
        [(AgePolicyAction::Warn, false), (AgePolicyAction::Error, true)]
    {
        let mut opts = default_opts(&registry);
        opts.trust.policy = Some(TrustPolicy::NoDowngrade);
        opts.metadata.ignore_missing_time_field = ignored_by_default;
        opts.registry_options_by_url = Some(BTreeMap::from([(
            registry.clone(),
            RegistryOptions { missing_time: Some(action), ..RegistryOptions::default() },
        )]));
        let result = create_npm_resolution_verifier(opts)
            .verify(
                &registry_resolution(),
                ctx(&"acme".parse::<PkgName>().expect("parse"), "1.1.0"),
            )
            .await;
        match action {
            AgePolicyAction::Warn => assert_eq!(result, ResolutionVerification::Ok),
            AgePolicyAction::Error => assert!(
                matches!(&result, ResolutionVerification::Err { code: "TRUST_DOWNGRADE", reason }
                    if reason.contains(r#"missing the "time" field"#)),
                "got {result:?}",
            ),
        }
    }
}

#[tokio::test]
async fn trust_downgrade_still_reported_when_ignored_and_time_is_complete() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let _full_mock = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_body(trust_downgrade_packument("acme").to_string())
        .expect(1)
        .create_async()
        .await;
    let mut opts = default_opts(&registry);
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.metadata.ignore_missing_time_field = true;
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), "1.1.0"),
    )
    .await;
    let ResolutionVerification::Err { code, reason } = result else {
        panic!("expected Err, got {result:?}");
    };
    assert_eq!(code, "TRUST_DOWNGRADE");
    assert!(reason.contains("trust downgrade"), "got reason: {reason}");
}

/// Dropping the missing-time tolerance invalidates a cached run that
/// may have waved entries through on it; adding the tolerance keeps a
/// stricter cached run trustworthy, since it accepted a subset of what
/// today's policy accepts.
#[test]
fn can_trust_past_check_tracks_ignore_missing_time_field() {
    let mut tolerant_opts = default_opts("https://registry.example/");
    tolerant_opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    tolerant_opts.metadata.ignore_missing_time_field = true;
    let tolerant = create_npm_resolution_verifier(tolerant_opts);

    let mut strict_opts = default_opts("https://registry.example/");
    strict_opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    let strict = create_npm_resolution_verifier(strict_opts);

    assert!(!strict.can_trust_past_check(tolerant.policy()));
    assert!(tolerant.can_trust_past_check(strict.policy()));
}

/// A record written before the field existed reads as intolerant, which
/// is the safe direction: it cannot have passed anything today's
/// stricter policy would reject.
#[test]
fn can_trust_past_check_reads_a_missing_tolerance_field_as_intolerant() {
    let mut opts = default_opts("https://registry.example/");
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    let verifier = create_npm_resolution_verifier(opts);

    let mut cached = verifier.policy().clone();
    cached.remove("minimumReleaseAgeIgnoreMissingTime");
    assert!(verifier.can_trust_past_check(&cached));
}

/// Earlier runs read `['myorg-*', '!myorg-risky']` as every package, and
/// recorded the same strings.
#[test]
fn can_trust_past_check_rejects_an_earlier_reading_of_negated_excludes() {
    for (patterns, trusted) in [(["myorg-*", "!myorg-risky"], false), (["myorg-*", "lodash"], true)]
    {
        let patterns = patterns.map(str::to_string).to_vec();
        let mut age_opts = default_opts("https://registry.example/");
        age_opts.release_age.exclude_patterns.clone_from(&patterns);
        let mut trust_opts = default_opts("https://registry.example/");
        trust_opts.trust.exclude_patterns = patterns;

        for opts in [age_opts, trust_opts] {
            let verifier = create_npm_resolution_verifier(opts);
            assert!(verifier.can_trust_past_check(verifier.policy()));
            let mut cached = verifier.policy().clone();
            cached.remove("negatedExcludes");
            assert_eq!(verifier.can_trust_past_check(&cached), trusted);
        }
    }
}

/// Repointing an alias is the change that matters: the alias set is
/// identical, so a digest over alias names alone would still trust the
/// cached policy and reuse resolutions fetched from the old host.
#[test]
fn can_trust_past_check_rejects_changed_named_registry_mapping() {
    let mut opts = default_opts("https://registry.example/");
    opts.registries_by_prefix.insert(
        "work".to_string(),
        "https://registry.work.example/".to_string(),
    );
    let verifier = create_npm_resolution_verifier(opts);
    let cached = verifier.policy().clone();
    let mut changed_opts = default_opts("https://registry.example/");
    changed_opts.registries_by_prefix.insert(
        "work".to_string(),
        "https://other.example/".to_string(),
    );
    let changed = create_npm_resolution_verifier(changed_opts);

    // Pins that the rejection below comes from the URL change and not from
    // something incidental to how the policy is built.
    assert!(verifier.can_trust_past_check(&cached));
    assert!(!changed.can_trust_past_check(&cached));
}

#[test]
fn can_trust_past_check_rejects_changed_default_registry() {
    let verifier = create_npm_resolution_verifier(default_opts("https://registry.example/"));
    let cached = verifier.policy().clone();
    let changed = create_npm_resolution_verifier(default_opts("https://other.example/"));

    assert!(verifier.can_trust_past_check(&cached));
    assert!(!changed.can_trust_past_check(&cached));
}

#[test]
fn can_trust_past_check_rejects_changed_scoped_registry() {
    let mut opts = default_opts("https://registry.example/");
    opts.registries.insert("@corp".to_string(), "https://npm.corp.example/".to_string());
    let verifier = create_npm_resolution_verifier(opts);
    let cached = verifier.policy().clone();

    let mut repointed_opts = default_opts("https://registry.example/");
    repointed_opts.registries.insert("@corp".to_string(), "https://evil.example/".to_string());
    let repointed = create_npm_resolution_verifier(repointed_opts);

    let removed = create_npm_resolution_verifier(default_opts("https://registry.example/"));

    let mut added_opts = default_opts("https://registry.example/");
    added_opts.registries.insert("@corp".to_string(), "https://npm.corp.example/".to_string());
    added_opts.registries.insert("@extra".to_string(), "https://extra.example/".to_string());
    let added = create_npm_resolution_verifier(added_opts);

    assert!(verifier.can_trust_past_check(&cached));
    assert!(!repointed.can_trust_past_check(&cached));
    assert!(!removed.can_trust_past_check(&cached));
    assert!(!added.can_trust_past_check(&cached));
}

#[test]
fn can_trust_past_check_rejects_missing_registries_routing() {
    let verifier = create_npm_resolution_verifier(default_opts("https://registry.example/"));
    let mut cached = verifier.policy().clone();
    assert!(verifier.can_trust_past_check(&cached));

    cached.remove("registriesRouting");
    assert!(!verifier.can_trust_past_check(&cached));
}

#[test]
fn can_trust_past_check_tracks_registry_options_and_time_field_support() {
    let registry = "https://registry.example/";
    let plain = create_npm_resolution_verifier(default_opts(registry));

    let mut empty_map_opts = default_opts(registry);
    empty_map_opts.registry_options_by_url = Some(std::collections::BTreeMap::from([(
        registry.to_string(),
        pnpm_lockfile::RegistryOptions::default(),
    )]));
    let empty_map = create_npm_resolution_verifier(empty_map_opts);
    assert!(plain.can_trust_past_check(empty_map.policy()));

    let mut pnpr_opts = default_opts(registry);
    pnpr_opts.registry_options_by_url = Some(std::collections::BTreeMap::from([(
        registry.to_string(),
        pnpm_lockfile::RegistryOptions {
            server_type: Some(pnpm_lockfile::RegistryServerType::Pnpr),
            ..Default::default()
        },
    )]));
    let pnpr = create_npm_resolution_verifier(pnpr_opts);
    assert!(!pnpr.can_trust_past_check(plain.policy()));
    assert!(!plain.can_trust_past_check(pnpr.policy()));

    let mut missing_options = plain.policy().clone();
    missing_options.remove("registryOptions");
    assert!(!plain.can_trust_past_check(&missing_options));
}

#[test]
fn can_trust_past_check_normalizes_registry_urls_and_matches_v11_digest() {
    let bare = create_npm_resolution_verifier(default_opts("https://registry.example"));
    let slash = create_npm_resolution_verifier(default_opts("https://registry.example/"));
    let default_port =
        create_npm_resolution_verifier(default_opts("https://REGISTRY.example:443/"));

    assert_eq!(bare.policy().get("registriesRouting"), slash.policy().get("registriesRouting"));
    assert_eq!(
        slash.policy().get("registriesRouting"),
        default_port.policy().get("registriesRouting"),
    );
    assert!(slash.can_trust_past_check(bare.policy()));
    assert!(default_port.can_trust_past_check(slash.policy()));

    let mut cross_stack_opts = default_opts("https://registry.npmjs.org");
    cross_stack_opts.registries.insert("@jsr".to_string(), "https://npm.jsr.io/".to_string());
    cross_stack_opts.registries.insert(
        "@foo".to_string(),
        "https://npm.corp.example:443/subpath".to_string(),
    );
    cross_stack_opts.registries.insert("@Foo".to_string(), "https://UPPER.example".to_string());
    let cross_stack = create_npm_resolution_verifier(cross_stack_opts);
    assert_eq!(
        cross_stack
            .policy()
            .get("registriesRouting")
            .and_then(serde_json::Value::as_str),
        Some("f0d898eb155ba369da30037757894816c7c572b33d75d2ea8196ca26bef3d559"),
    );
}

/// A cache record that predates the tarball-URL binding rule (no
/// `tarballUrlBinding` marker) can't be trusted to have enforced it,
/// so it's rejected and forces a re-verification.
#[test]
fn can_trust_past_check_rejects_missing_tarball_url_binding() {
    let mut opts = default_opts("https://registry.example/");
    opts.release_age.minimum_minutes = Some(60 * 24);
    let verifier = create_npm_resolution_verifier(opts);

    // Otherwise-compatible cached policy, but without the binding marker.
    let mut cached = serde_json::Map::new();
    cached.insert("integrityRequired".to_string(), true.into());
    cached.insert("minimumReleaseAge".to_string(), (60 * 24 * 7).into());
    cached.insert("minimumReleaseAgeExclude".to_string(), serde_json::Value::Array(vec![]));
    cached.insert("trustPolicy".to_string(), serde_json::Value::Null);
    cached.insert("trustPolicyExclude".to_string(), serde_json::Value::Array(vec![]));
    cached.insert("trustPolicyIgnoreAfter".to_string(), serde_json::Value::Null);
    assert!(!verifier.can_trust_past_check(&cached));
}

/// Same rule for the missing-integrity check: a record written before
/// the rule existed can't prove it rejected unverifiable tarballs, so
/// the lockfile is re-verified rather than trusted.
#[test]
fn can_trust_past_check_rejects_missing_integrity_required() {
    let mut opts = default_opts("https://registry.example/");
    opts.release_age.minimum_minutes = Some(60 * 24);
    let verifier = create_npm_resolution_verifier(opts);

    let mut cached = serde_json::Map::new();
    cached.insert("tarballUrlBinding".to_string(), true.into());
    cached.insert("minimumReleaseAge".to_string(), (60 * 24 * 7).into());
    cached.insert("minimumReleaseAgeExclude".to_string(), serde_json::Value::Array(vec![]));
    cached.insert("trustPolicy".to_string(), serde_json::Value::Null);
    cached.insert("trustPolicyExclude".to_string(), serde_json::Value::Array(vec![]));
    cached.insert("trustPolicyIgnoreAfter".to_string(), serde_json::Value::Null);
    assert!(!verifier.can_trust_past_check(&cached));
}

/// Any drift in the exclude list invalidates the cached run, even
/// when the drift would have been more permissive (an extra entry):
/// the check is a stricter-than-necessary identity comparison.
#[test]
fn can_trust_past_check_rejects_changed_exclude_list() {
    let mut opts = default_opts("https://registry.example/");
    opts.release_age.minimum_minutes = Some(60 * 24);
    opts.release_age.exclude_patterns = vec!["acme".to_string()];
    opts.release_age.exclude =
        Some(create_package_version_policy(["acme".to_string()]).expect("policy"));
    let verifier = create_npm_resolution_verifier(opts);

    let mut cached = serde_json::Map::new();
    cached.insert("tarballUrlBinding".to_string(), true.into());
    cached.insert("integrityRequired".to_string(), true.into());
    cached.insert("minimumReleaseAge".to_string(), (60 * 24).into());
    cached.insert("minimumReleaseAgeExclude".to_string(), serde_json::Value::Array(vec![]));
    cached.insert("trustPolicy".to_string(), serde_json::Value::Null);
    cached.insert("trustPolicyExclude".to_string(), serde_json::Value::Array(vec![]));
    cached.insert("trustPolicyIgnoreAfter".to_string(), serde_json::Value::Null);
    assert!(!verifier.can_trust_past_check(&cached));
}

/// Switching trust policy on or off invalidates the cached run.
#[test]
fn can_trust_past_check_rejects_changed_trust_policy() {
    let mut opts = default_opts("https://registry.example/");
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    let verifier = create_npm_resolution_verifier(opts);

    let mut cached = serde_json::Map::new();
    cached.insert("tarballUrlBinding".to_string(), true.into());
    cached.insert("integrityRequired".to_string(), true.into());
    cached.insert("minimumReleaseAge".to_string(), 0.into());
    cached.insert("minimumReleaseAgeExclude".to_string(), serde_json::Value::Array(vec![]));
    cached.insert("trustPolicy".to_string(), serde_json::Value::Null);
    cached.insert("trustPolicyExclude".to_string(), serde_json::Value::Array(vec![]));
    cached.insert("trustPolicyIgnoreAfter".to_string(), serde_json::Value::Null);
    assert!(!verifier.can_trust_past_check(&cached));
}

/// Changing `trustPolicyIgnoreAfter` (or going from set to unset)
/// invalidates the cache.
#[test]
fn can_trust_past_check_rejects_changed_ignore_after() {
    let mut opts = default_opts("https://registry.example/");
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.trust.ignore_after = Some(60 * 24 * 14);
    let verifier = create_npm_resolution_verifier(opts);

    let mut cached = serde_json::Map::new();
    cached.insert("tarballUrlBinding".to_string(), true.into());
    cached.insert("integrityRequired".to_string(), true.into());
    cached.insert("minimumReleaseAge".to_string(), 0.into());
    cached.insert("minimumReleaseAgeExclude".to_string(), serde_json::Value::Array(vec![]));
    cached.insert("trustPolicy".to_string(), serde_json::Value::String("no-downgrade".into()));
    cached.insert("trustPolicyExclude".to_string(), serde_json::Value::Array(vec![]));
    cached.insert("trustPolicyIgnoreAfter".to_string(), serde_json::Value::Null);
    assert!(!verifier.can_trust_past_check(&cached));
}

fn fast_retries(retries: u32) -> RetryOpts {
    RetryOpts {
        retries,
        factor: 1,
        min_timeout: Duration::from_millis(1),
        max_timeout: Duration::from_millis(1),
    }
}

/// Three transient registry failures, then `body`. `retries: 3` is three
/// retries after the first attempt, so the fourth response is the one
/// the trust check is allowed to judge.
async fn fail_then(
    server: &mut mockito::ServerGuard,
    body: &str,
) -> (mockito::Mock, mockito::Mock, mockito::Mock) {
    let unavailable = server
        .mock("GET", "/acme")
        .with_status(500)
        .expect(2)
        .create_async()
        .await;
    // Truncated gzip is reqwest's "error decoding response body".
    let truncated = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("content-encoding", "gzip")
        .with_body("this is not valid gzip")
        .expect(1)
        .create_async()
        .await;
    let packument = server
        .mock("GET", "/acme")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;
    (unavailable, truncated, packument)
}

#[tokio::test]
async fn trust_check_passes_after_transient_metadata_failures() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let (unavailable, truncated, packument) =
        fail_then(&mut server, &stable_trust_packument("acme").to_string()).await;
    let mut opts = default_opts(&registry);
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.metadata.retry_opts = fast_retries(3);
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), "1.1.0"),
    )
    .await;
    assert_eq!(result, ResolutionVerification::Ok);
    unavailable.assert_async().await;
    truncated.assert_async().await;
    packument.assert_async().await;
}

#[tokio::test]
async fn trust_downgrade_still_fails_after_transient_metadata_failures() {
    let mut server = mockito::Server::new_async().await;
    let registry = format!("{}/", server.url());
    let (unavailable, truncated, packument) =
        fail_then(&mut server, &trust_downgrade_packument("acme").to_string()).await;
    let mut opts = default_opts(&registry);
    opts.trust.policy = Some(TrustPolicy::NoDowngrade);
    opts.metadata.retry_opts = fast_retries(3);
    opts.now = Some(now_at("2025-12-01T00:00:00Z"));
    let verifier = create_npm_resolution_verifier(opts);
    let result = verifier.verify(
        &registry_resolution(),
        ctx(&"acme".parse::<PkgName>().expect("parse"), "1.1.0"),
    )
    .await;
    let ResolutionVerification::Err { code, reason } = result else {
        panic!("expected Err, got {result:?}");
    };
    assert_eq!(code, "TRUST_DOWNGRADE");
    assert!(reason.contains("trust downgrade"), "got reason: {reason}");
    assert!(
        !reason.contains("Failed to fetch") && !reason.contains("decoding response body"),
        "a successful fetch must not be reported as a transport failure: {reason}",
    );
    unavailable.assert_async().await;
    truncated.assert_async().await;
    packument.assert_async().await;
}
