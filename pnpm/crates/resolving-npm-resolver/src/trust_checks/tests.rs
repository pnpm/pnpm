use std::{
    collections::HashMap,
    sync::Arc,
};

use jiff::Timestamp;
use pnpm_registry::Package;
use pnpm_version_policy::create_package_version_policy;

use super::{
    TrustCheckOptions,
    TrustViolation,
    fail_if_trust_downgraded,
};

fn mutate_time(meta: &mut Package, f: impl FnOnce(&mut HashMap<String, serde_json::Value>)) {
    if let Some(time) = &meta.time {
        let mut map = time.as_ref().clone();
        f(&mut map);
        meta.time = Some(Arc::new(map));
    }
}

#[derive(Clone, Copy)]
enum Evidence {
    None,
    Provenance,
    TrustedPublisher,
    StagedPublish,
}

/// Build a JSON object for a single version with the trust-evidence
/// shape the verifier reads (`_npmUser.approver`,
/// `_npmUser.trustedPublisher`, or `dist.attestations.provenance`).
fn version_json(name: &str, version: &str, evidence: Evidence) -> serde_json::Value {
    let mut dist = serde_json::json!({
        "integrity": "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        "shasum": "0000000000000000000000000000000000000000",
        "tarball": format!("https://registry/{name}-{version}.tgz")
    });
    if matches!(
        evidence,
        Evidence::Provenance | Evidence::TrustedPublisher | Evidence::StagedPublish,
    ) {
        dist["attestations"] = serde_json::json!({
            "provenance": { "predicateType": "https://slsa.dev/provenance/v1" }
        });
    }

    let mut version_obj = serde_json::json!({
        "name": name,
        "version": version,
        "dist": dist,
    });
    if matches!(evidence, Evidence::TrustedPublisher) {
        version_obj["_npmUser"] = serde_json::json!({
            "trustedPublisher": { "id": "github", "oidcConfigId": "release" }
        });
    }
    if matches!(evidence, Evidence::StagedPublish) {
        version_obj["_npmUser"] = serde_json::json!({
            "approver": { "name": "approver", "email": "approver@example.com" }
        });
    }
    version_obj
}

fn make_package(name: &str, versions: &[(&str, &str, Evidence)]) -> Package {
    let versions_json: serde_json::Map<String, serde_json::Value> = versions
        .iter()
        .map(|(v, _, ev)| ((*v).to_string(), version_json(name, v, *ev)))
        .collect();
    let time_json: serde_json::Map<String, serde_json::Value> = versions
        .iter()
        .map(|(v, t, _)| ((*v).to_string(), serde_json::Value::String((*t).to_string())))
        .collect();
    let body = serde_json::json!({
        "name": name,
        "dist-tags": {},
        "time": time_json,
        "versions": versions_json,
    });
    serde_json::from_value(body).expect("deserialize fixture Package")
}

fn now_at(date: &str) -> Timestamp {
    pnpm_time::parse_rfc3339(date).expect("parse RFC3339")
}

#[test]
fn first_version_passes_with_no_history() {
    let meta = make_package("acme", &[("1.0.0", "2025-01-10T00:00:00.000Z", Evidence::None)]);
    fail_if_trust_downgraded(&meta, "1.0.0", &TrustCheckOptions::default())
        .expect("no prior history → no downgrade possible");
}

#[test]
fn trusted_publisher_to_provenance_downgrade_fails() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::TrustedPublisher),
            ("1.1.0", "2025-02-01T00:00:00.000Z", Evidence::Provenance),
        ],
    );
    let err = fail_if_trust_downgraded(&meta, "1.1.0", &TrustCheckOptions::default())
        .expect_err("trusted-publisher → provenance is a downgrade");
    assert!(matches!(err, TrustViolation::TrustDowngrade { .. }), "got {err:?}");
}

#[test]
fn staged_publish_to_trusted_publisher_downgrade_fails() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::StagedPublish),
            ("2.0.0", "2025-02-01T00:00:00.000Z", Evidence::TrustedPublisher),
        ],
    );
    let err = fail_if_trust_downgraded(&meta, "2.0.0", &TrustCheckOptions::default())
        .expect_err("staged-publish → trusted-publisher is a downgrade");
    assert!(matches!(err, TrustViolation::TrustDowngrade { .. }), "got {err:?}");
}

#[test]
fn provenance_to_unsigned_downgrade_fails() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::Provenance),
            ("1.1.0", "2025-02-01T00:00:00.000Z", Evidence::None),
        ],
    );
    let err = fail_if_trust_downgraded(&meta, "1.1.0", &TrustCheckOptions::default())
        .expect_err("provenance → no evidence is a downgrade");
    assert!(matches!(err, TrustViolation::TrustDowngrade { .. }), "got {err:?}");
}

#[test]
fn trusted_publisher_to_unsigned_downgrade_fails() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::None),
            ("2.0.0", "2025-02-01T00:00:00.000Z", Evidence::TrustedPublisher),
            ("3.0.0", "2025-03-01T00:00:00.000Z", Evidence::None),
        ],
    );
    let err = fail_if_trust_downgraded(&meta, "3.0.0", &TrustCheckOptions::default())
        .expect_err("trusted-publisher → no evidence is a downgrade");
    assert!(matches!(err, TrustViolation::TrustDowngrade { .. }), "got {err:?}");
}

#[test]
fn no_evidence_anywhere_passes() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::None),
            ("2.0.0", "2025-02-01T00:00:00.000Z", Evidence::None),
        ],
    );
    fail_if_trust_downgraded(&meta, "2.0.0", &TrustCheckOptions::default())
        .expect("no evidence anywhere → no downgrade possible");
}

#[test]
fn equal_rank_passes() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::Provenance),
            ("1.1.0", "2025-02-01T00:00:00.000Z", Evidence::Provenance),
        ],
    );
    fail_if_trust_downgraded(&meta, "1.1.0", &TrustCheckOptions::default())
        .expect("equal rank should pass");
}

#[test]
fn rank_upgrade_passes() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::Provenance),
            ("1.1.0", "2025-02-01T00:00:00.000Z", Evidence::TrustedPublisher),
        ],
    );
    fail_if_trust_downgraded(&meta, "1.1.0", &TrustCheckOptions::default())
        .expect("rank upgrade should pass");
}

#[test]
fn later_publish_does_not_downgrade_earlier_version() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::None),
            ("1.1.0", "2025-02-01T00:00:00.000Z", Evidence::TrustedPublisher),
        ],
    );
    fail_if_trust_downgraded(&meta, "1.0.0", &TrustCheckOptions::default())
        .expect("history walk excludes versions newer than the target");
}

#[test]
fn stable_version_ignores_prerelease_history() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0-alpha.1", "2025-01-01T00:00:00.000Z", Evidence::TrustedPublisher),
            ("1.0.0", "2025-02-01T00:00:00.000Z", Evidence::None),
        ],
    );
    fail_if_trust_downgraded(&meta, "1.0.0", &TrustCheckOptions::default())
        .expect("prerelease history is excluded when target is stable");
}

#[test]
fn prerelease_target_compares_against_prerelease_history() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0-alpha.1", "2025-01-01T00:00:00.000Z", Evidence::TrustedPublisher),
            ("1.0.0-alpha.2", "2025-02-01T00:00:00.000Z", Evidence::None),
        ],
    );
    let err = fail_if_trust_downgraded(&meta, "1.0.0-alpha.2", &TrustCheckOptions::default())
        .expect_err("prerelease target sees prerelease history");
    assert!(matches!(err, TrustViolation::TrustDowngrade { .. }), "got {err:?}");
}

#[test]
fn ignore_after_skips_check_for_settled_versions() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::TrustedPublisher),
            ("1.1.0", "2025-01-15T00:00:00.000Z", Evidence::None),
        ],
    );
    let opts = TrustCheckOptions {
        trust_policy_ignore_after_minutes: Some(7 * 24 * 60),
        now: Some(now_at("2025-05-01T00:00:00.000Z")),
        ..Default::default()
    };
    fail_if_trust_downgraded(&meta, "1.1.0", &opts).expect("settled-enough version skips check");
}

#[test]
fn ignore_after_still_checks_fresh_versions() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::TrustedPublisher),
            ("1.1.0", "2025-01-15T00:00:00.000Z", Evidence::None),
        ],
    );
    let opts = TrustCheckOptions {
        trust_policy_ignore_after_minutes: Some(7 * 24 * 60),
        now: Some(now_at("2025-01-16T00:00:00.000Z")),
        ..Default::default()
    };
    let err = fail_if_trust_downgraded(&meta, "1.1.0", &opts)
        .expect_err("fresh version still gets checked");
    assert!(matches!(err, TrustViolation::TrustDowngrade { .. }), "got {err:?}");
}

#[test]
fn exclude_any_version_short_circuits_check() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::TrustedPublisher),
            ("1.1.0", "2025-02-01T00:00:00.000Z", Evidence::None),
        ],
    );
    let exclude = create_package_version_policy(["acme"]).unwrap();
    let opts = TrustCheckOptions { trust_policy_exclude: Some(&exclude), ..Default::default() };
    fail_if_trust_downgraded(&meta, "1.1.0", &opts).expect("acme excluded → check short-circuits");
}

#[test]
fn exclude_exact_version_short_circuits_check() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::TrustedPublisher),
            ("1.1.0", "2025-02-01T00:00:00.000Z", Evidence::None),
        ],
    );
    let exclude = create_package_version_policy(["acme@1.1.0"]).unwrap();
    let opts = TrustCheckOptions { trust_policy_exclude: Some(&exclude), ..Default::default() };
    fail_if_trust_downgraded(&meta, "1.1.0", &opts)
        .expect("acme@1.1.0 excluded → check short-circuits");

    let err = fail_if_trust_downgraded(&meta, "1.0.0", &opts).err();
    assert!(err.is_none(), "1.0.0 has its own trusted-publisher → passes");
}

#[test]
fn exclude_exact_version_with_missing_time_does_not_fail() {
    let mut meta = make_package("acme", &[("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::None)]);
    mutate_time(&mut meta, |time| {
        time.clear();
    });
    let exclude = create_package_version_policy(["acme@1.0.0"]).unwrap();
    let opts = TrustCheckOptions { trust_policy_exclude: Some(&exclude), ..Default::default() };
    fail_if_trust_downgraded(&meta, "1.0.0", &opts)
        .expect("excluded version short-circuits before the missing-time check");
}

#[test]
fn exclude_package_name_with_missing_time_does_not_fail() {
    let mut meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::None),
            ("2.0.0", "2025-02-01T00:00:00.000Z", Evidence::None),
        ],
    );
    mutate_time(&mut meta, |time| {
        time.clear();
    });
    let exclude = create_package_version_policy(["acme"]).unwrap();
    let opts = TrustCheckOptions { trust_policy_exclude: Some(&exclude), ..Default::default() };
    fail_if_trust_downgraded(&meta, "2.0.0", &opts)
        .expect("excluded package short-circuits before the missing-time check");
}

#[test]
fn missing_time_surfaces_trust_check_failed() {
    let mut meta = make_package("acme", &[("1.0.0", "2025-01-10T00:00:00.000Z", Evidence::None)]);
    mutate_time(&mut meta, |time| {
        time.clear();
    });
    let err = fail_if_trust_downgraded(&meta, "1.0.0", &TrustCheckOptions::default())
        .expect_err("missing time should fail with TrustCheckFailed");
    assert!(matches!(err, TrustViolation::TrustCheckFailed { .. }), "got {err:?}");
}

#[test]
fn unparsable_timestamp_surfaces_trust_check_failed() {
    let mut meta = make_package("acme", &[("1.0.0", "2025-01-10T00:00:00.000Z", Evidence::None)]);
    mutate_time(&mut meta, |time| {
        time.insert("1.0.0".to_string(), serde_json::Value::String("not-a-date".to_string()));
    });
    let err = fail_if_trust_downgraded(&meta, "1.0.0", &TrustCheckOptions::default())
        .expect_err("unparsable timestamp should fail");
    assert!(matches!(err, TrustViolation::TrustCheckFailed { .. }), "got {err:?}");
}

/// Regression: a prior version with no entry in the `time` map must
/// not abort the history walk. The scan needs to consult every
/// other prior version's evidence so a stronger-evidence ancestor
/// (here `1.0.0` with `TrustedPublisher`) still gates downgrades to
/// a weaker successor (`1.1.0` with no evidence). Without the
/// per-version `continue`, a single missing-time entry would mask
/// the entire ancestry and let the downgrade slip through.
#[test]
fn prior_version_missing_time_does_not_mask_trust_history() {
    let mut meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::TrustedPublisher),
            ("1.0.1", "2025-01-15T00:00:00.000Z", Evidence::Provenance),
            ("1.1.0", "2025-02-01T00:00:00.000Z", Evidence::None),
        ],
    );
    mutate_time(&mut meta, |time| {
        time.remove("1.0.1");
    });
    let err = fail_if_trust_downgraded(&meta, "1.1.0", &TrustCheckOptions::default())
        .expect_err("missing-time on a prior version must not mask the 1.0.0 baseline");
    assert!(matches!(err, TrustViolation::TrustDowngrade { .. }), "got {err:?}");
}

/// A prior version whose manifest fragment does not decode fails the
/// check closed (`TrustCheckFailed`) instead of being skipped, the
/// skipped fragment could be the strongest prior evidence, and
/// passing without it would let a downgrade through undetected.
#[test]
fn undecodable_prior_version_fails_closed() {
    let body = serde_json::json!({
        "name": "acme",
        "dist-tags": {},
        "time": {
            "1.0.0": "2025-01-01T00:00:00.000Z",
            "1.1.0": "2025-02-01T00:00:00.000Z",
        },
        "versions": {
            "1.0.0": { "dist": "not-an-object" },
            "1.1.0": version_json("acme", "1.1.0", Evidence::None),
        },
    });
    let meta: Package = serde_json::from_value(body).expect("deserialize fixture Package");
    let err = fail_if_trust_downgraded(&meta, "1.1.0", &TrustCheckOptions::default())
        .expect_err("undecodable prior manifest must fail the trust check");
    assert!(matches!(err, TrustViolation::TrustCheckFailed { .. }), "got {err:?}");
}

#[test]
fn compact_history_detects_trust_evidence_without_a_full_manifest() {
    let body = serde_json::json!({
        "name": "acme",
        "dist-tags": {},
        "time": {
            "1.0.0": "2025-01-01T00:00:00.000Z",
            "1.1.0": "2025-02-01T00:00:00.000Z",
        },
        "versions": {
            "1.0.0": { "_npmUser": { "approver": { "name": "a", "email": "a@example.com" } } },
            "1.1.0": version_json("acme", "1.1.0", Evidence::None),
        },
    });
    let meta: Package = serde_json::from_value(body).expect("deserialize fixture Package");

    assert!(meta.versions.get("1.0.0").is_none());
    let error = fail_if_trust_downgraded(&meta, "1.1.0", &TrustCheckOptions::default())
        .expect_err("the earlier staged publish must remain the trust baseline");
    assert!(matches!(error, TrustViolation::TrustDowngrade { .. }), "got {error:?}");
}

#[test]
fn compact_history_keeps_same_day_publish_order_for_trust_checks() {
    let meta = make_package(
        "acme",
        &[
            ("1.0.0", "2025-01-01T01:00:00.000Z", Evidence::StagedPublish),
            ("1.1.0", "2025-01-01T20:00:00.000Z", Evidence::None),
        ],
    );
    let err = fail_if_trust_downgraded(&meta, "1.1.0", &TrustCheckOptions::default())
        .expect_err("same-day staged evidence must remain the trust baseline");
    assert!(matches!(err, TrustViolation::TrustDowngrade { .. }), "got {err:?}");
}

mod ignore_missing_time_field {
    use pnpm_registry::Package;

    use super::{
        super::{
            TrustCheckOptions,
            TrustViolation,
            fail_if_trust_downgraded,
        },
        Evidence,
        make_package,
        mutate_time,
        version_json,
    };

    /// A downgrade candidate (provenance → nothing) whose `time` map is
    /// absent as a whole, as from a registry that strips the field.
    fn time_free_package() -> Package {
        let mut meta = make_package(
            "timeless",
            &[
                ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::Provenance),
                ("2.0.0", "2025-02-01T00:00:00.000Z", Evidence::None),
            ],
        );
        meta.time = None;
        meta
    }

    #[test]
    fn fails_when_the_flag_is_off() {
        let meta = time_free_package();
        let err = fail_if_trust_downgraded(&meta, "2.0.0", &TrustCheckOptions::default())
            .expect_err("a time-free packument fails closed without the opt-in");
        let TrustViolation::TrustCheckFailed { reason } = err else {
            panic!("expected TrustCheckFailed, got {err:?}");
        };
        assert!(reason.contains(r#"missing the "time" field"#), "got reason: {reason}");
    }

    #[test]
    fn skips_the_check_when_the_flag_is_on() {
        let meta = time_free_package();
        let opts = TrustCheckOptions { ignore_missing_time_field: true, ..Default::default() };
        fail_if_trust_downgraded(&meta, "2.0.0", &opts)
            .expect("the opt-in skips the check on a packument with no time map");
    }

    /// A registry that leaves some versions out of `time` cannot date the
    /// version under check either, so the opt-in skips the check.
    #[test]
    fn skips_the_check_when_the_time_map_omits_the_version() {
        let mut meta = make_package(
            "timeless",
            &[
                ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::Provenance),
                ("2.0.0", "2025-02-01T00:00:00.000Z", Evidence::None),
            ],
        );
        mutate_time(&mut meta, |time| {
            time.remove("2.0.0");
        });
        let opts = TrustCheckOptions { ignore_missing_time_field: true, ..Default::default() };
        fail_if_trust_downgraded(&meta, "2.0.0", &opts)
            .expect("the opt-in skips the check on a version the registry does not date");
    }

    /// A packument that does not list the version is saying it does not
    /// have it, so the gap stays a hard failure no matter how the flag is
    /// set.
    #[test]
    fn still_fails_when_the_packument_does_not_list_the_version() {
        let meta = make_package(
            "timeless",
            &[("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::Provenance)],
        );
        let opts = TrustCheckOptions { ignore_missing_time_field: true, ..Default::default() };
        let err = fail_if_trust_downgraded(&meta, "2.0.0", &opts)
            .expect_err("an unlisted version is not a registry that omits the field");
        let TrustViolation::TrustCheckFailed { reason } = err else {
            panic!("expected TrustCheckFailed, got {err:?}");
        };
        assert!(reason.contains("missing time for version 2.0.0"), "got reason: {reason}");
    }

    /// The opt-in covers a registry that cannot date its releases, not a
    /// version it does not list.
    #[test]
    fn still_fails_without_a_time_map_when_the_version_is_not_listed() {
        let opts = TrustCheckOptions { ignore_missing_time_field: true, ..Default::default() };
        let err = fail_if_trust_downgraded(&time_free_package(), "3.0.0", &opts)
            .expect_err("an unlisted version fails closed");
        assert!(matches!(err, TrustViolation::TrustCheckFailed { .. }), "got {err:?}");
    }

    /// An undated version with stronger evidence may have come first, so
    /// the check cannot rule out a downgrade.
    fn undated_provenance_package() -> Package {
        let mut meta = make_package(
            "timeless",
            &[
                ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::Provenance),
                ("2.0.0", "2025-02-01T00:00:00.000Z", Evidence::None),
            ],
        );
        mutate_time(&mut meta, |time| {
            time.remove("1.0.0");
        });
        meta
    }

    #[test]
    fn an_undated_stronger_version_fails_when_the_flag_is_off() {
        let err = fail_if_trust_downgraded(
            &undated_provenance_package(),
            "2.0.0",
            &TrustCheckOptions::default(),
        )
        .expect_err("an undated stronger version leaves the downgrade undecided");
        assert!(matches!(err, TrustViolation::TrustCheckFailed { .. }), "got {err:?}");
    }

    #[test]
    fn an_undated_stronger_version_skips_the_check_when_the_flag_is_on() {
        let opts = TrustCheckOptions { ignore_missing_time_field: true, ..Default::default() };
        fail_if_trust_downgraded(&undated_provenance_package(), "2.0.0", &opts)
            .expect("the opt-in skips a check the history cannot decide");
    }

    /// Every undated entry is decoded before one that outranks the
    /// current version is reported, so an undecodable entry fails the check
    /// whichever order the versions come in.
    #[test]
    fn an_undecodable_undated_version_fails_in_either_order() {
        let provenance = |version: &str| version_json("acme", version, Evidence::Provenance);
        let undecodable = serde_json::json!({ "dist": "not-an-object" });
        for (first, second) in
            [(undecodable.clone(), provenance("1.0.1")), (provenance("1.0.0"), undecodable)]
        {
            let body = serde_json::json!({
                "name": "acme",
                "dist-tags": {},
                "time": { "2.0.0": "2025-02-01T00:00:00.000Z" },
                "versions": {
                    "1.0.0": first,
                    "1.0.1": second,
                    "2.0.0": version_json("acme", "2.0.0", Evidence::None),
                },
            });
            let meta: Package = serde_json::from_value(body).expect("deserialize");
            let opts = TrustCheckOptions { ignore_missing_time_field: true, ..Default::default() };
            let err = fail_if_trust_downgraded(&meta, "2.0.0", &opts)
                .expect_err("an undecodable entry fails closed");
            assert!(matches!(err, TrustViolation::TrustCheckFailed { .. }), "got {err:?}");
        }
    }

    /// A timestamp that does not parse dates nothing, so the version is
    /// treated like an undated one.
    #[test]
    fn an_unparsable_timestamp_on_a_stronger_version_fails_when_the_flag_is_off() {
        let mut meta = make_package(
            "acme",
            &[
                ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::StagedPublish),
                ("2.0.0", "2025-02-01T00:00:00.000Z", Evidence::Provenance),
            ],
        );
        mutate_time(&mut meta, |time| {
            time.insert("1.0.0".to_string(), "not-a-date".into());
        });
        let err = fail_if_trust_downgraded(&meta, "2.0.0", &TrustCheckOptions::default())
            .expect_err("an unparsable stronger version leaves the downgrade undecided");
        assert!(matches!(err, TrustViolation::TrustCheckFailed { .. }), "got {err:?}");
    }

    #[test]
    fn still_reports_a_downgrade_when_the_time_map_is_complete() {
        let meta = make_package(
            "timeless",
            &[
                ("1.0.0", "2025-01-01T00:00:00.000Z", Evidence::Provenance),
                ("2.0.0", "2025-02-01T00:00:00.000Z", Evidence::None),
            ],
        );
        let opts = TrustCheckOptions { ignore_missing_time_field: true, ..Default::default() };
        let err = fail_if_trust_downgraded(&meta, "2.0.0", &opts)
            .expect_err("the opt-in must not blind a check that has the dates it needs");
        assert!(matches!(err, TrustViolation::TrustDowngrade { .. }), "got {err:?}");
    }
}

mod get_trust_evidence {
    use pnpm_registry::PackageVersion;

    use super::{
        Evidence,
        version_json,
    };
    use crate::trust_checks::{
        TrustEvidence,
        get_trust_evidence,
    };

    fn parse(version: serde_json::Value) -> PackageVersion {
        serde_json::from_value(version).expect("deserialize fixture PackageVersion")
    }

    #[test]
    fn trusted_publisher_without_provenance_is_none() {
        let mut version = version_json("acme", "1.0.0", Evidence::None);
        version["_npmUser"] = serde_json::json!({
            "trustedPublisher": { "id": "github", "oidcConfigId": "release" }
        });
        assert!(get_trust_evidence(&parse(version)).is_none());
    }

    #[test]
    fn trusted_publisher_with_provenance_ranks_strongest() {
        let version = version_json("acme", "1.0.0", Evidence::TrustedPublisher);
        assert!(matches!(
            get_trust_evidence(&parse(version)),
            Some(TrustEvidence::TrustedPublisher)
        ),);
    }

    #[test]
    fn approver_ranks_as_staged_publish() {
        let version = version_json("acme", "1.0.0", Evidence::StagedPublish);
        assert!(matches!(get_trust_evidence(&parse(version)), Some(TrustEvidence::StagedPublish)));
    }

    #[test]
    fn approver_outranks_trusted_publisher() {
        let mut version = version_json("acme", "1.0.0", Evidence::TrustedPublisher);
        version["_npmUser"]["approver"] =
            serde_json::json!({ "name": "approver", "email": "approver@example.com" });
        assert!(matches!(get_trust_evidence(&parse(version)), Some(TrustEvidence::StagedPublish)));
    }

    #[test]
    fn provenance_alone_ranks_as_provenance() {
        let version = version_json("acme", "1.0.0", Evidence::Provenance);
        assert!(matches!(get_trust_evidence(&parse(version)), Some(TrustEvidence::Provenance)));
    }

    #[test]
    fn no_evidence_returns_none() {
        let version = version_json("acme", "1.0.0", Evidence::None);
        assert!(get_trust_evidence(&parse(version)).is_none());
    }

    #[test]
    fn npm_user_without_trusted_publisher_is_none() {
        let mut version = version_json("acme", "1.0.0", Evidence::None);
        version["_npmUser"] = serde_json::json!({ "name": "alice", "email": "alice@example.com" });
        assert!(get_trust_evidence(&parse(version)).is_none());
    }
}

mod get_trust_evidence_compact {
    use pnpm_registry::VersionTrustMetadata;

    use crate::trust_checks::{
        TrustEvidence,
        get_trust_evidence_compact,
    };

    fn classify(version: serde_json::Value) -> Option<TrustEvidence> {
        let metadata: VersionTrustMetadata =
            serde_json::from_value(version).expect("deserialize trust metadata");
        get_trust_evidence_compact(&metadata)
    }

    #[test]
    fn provenance_is_lowest_rank() {
        assert_eq!(
            classify(serde_json::json!({
                "dist": {"attestations": {"provenance": true}}
            })),
            Some(TrustEvidence::Provenance),
        );
    }

    #[test]
    fn trusted_publisher_requires_provenance() {
        assert_eq!(
            classify(serde_json::json!({
                "_npmUser": {"trustedPublisher": true}
            })),
            None,
        );
        assert_eq!(
            classify(serde_json::json!({
                "_npmUser": {"trustedPublisher": true},
                "dist": {"attestations": {"provenance": true}}
            })),
            Some(TrustEvidence::TrustedPublisher),
        );
    }

    #[test]
    fn approver_is_highest_rank() {
        assert_eq!(
            classify(serde_json::json!({
                "_npmUser": {"approver": true},
                "dist": {"attestations": {"provenance": true}}
            })),
            Some(TrustEvidence::StagedPublish),
        );
    }
}

/// pnpr's own package document gives every version published before its
/// publish-time window the same time, `timesSince`.
#[test]
fn versions_published_at_the_same_time_are_ordered_by_semver() {
    let document = serde_json::json!({
        "name": "acme",
        "distTags": { "latest": "2.0.0" },
        "timesSince": "2025-01-01T00:00:00.000Z",
        "versions": {
            "1.0.0": { "trust": "trustedPublisher", "manifest": {} },
            "1.1.0": { "manifest": {} },
            "2.0.0": { "time": "2025-03-01T00:00:00.000Z", "trust": "trustedPublisher", "manifest": {} },
        },
    });
    let meta = pnpm_registry::parse_install_v2(&document.to_string()).expect("parse");
    let err = fail_if_trust_downgraded(&meta, "1.1.0", &TrustCheckOptions::default())
        .expect_err("an older version without evidence is a downgrade");
    assert!(matches!(err, TrustViolation::TrustDowngrade { .. }), "got {err:?}");
    fail_if_trust_downgraded(&meta, "1.0.0", &TrustCheckOptions::default())
        .expect("a later version published at the same time is not earlier");
}

/// The resolver hands out a version's manifest serialized from its
/// [`pnpm_registry::PackageVersion`], so the manifest classification has to
/// read the fields that serialization writes.
#[test]
fn manifest_evidence_matches_version_evidence() {
    use super::{
        TrustEvidence,
        get_manifest_trust_evidence,
        get_trust_evidence,
    };
    for (evidence, expected) in [
        (Evidence::None, None),
        (Evidence::Provenance, Some(TrustEvidence::Provenance)),
        (Evidence::TrustedPublisher, Some(TrustEvidence::TrustedPublisher)),
        (Evidence::StagedPublish, Some(TrustEvidence::StagedPublish)),
    ] {
        let version: pnpm_registry::PackageVersion =
            serde_json::from_value(version_json("acme", "1.0.0", evidence)).expect("parse version");
        let manifest = serde_json::to_value(&version).expect("serialize version");
        assert_eq!(get_trust_evidence(&version), expected);
        assert_eq!(get_manifest_trust_evidence(&manifest), expected);
    }
}
