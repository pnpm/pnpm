use std::{
    sync::Arc,
    time::Duration,
};

use jiff::{
    SignedDuration,
    Timestamp,
};
use pnpr_config::ReleaseAgePolicy;
use pnpr_osv::OsvIndex;
use pnpr_package_name::CanonicalPackageName;
use serde_json::{
    Value,
    json,
};

use super::{
    DistTagHistory,
    ReleaseAgeFilter,
    Sighting,
    version_access::{
        ensure_release_age_allowed,
        published_in,
    },
};
use crate::server::upstream_packuments::CommitMark;
use pnpr_error::RegistryError;

const DAY: Duration = Duration::from_hours(24);

/// One instant for the whole test binary. The tarball gate reads the clock,
/// and every age here is whole days, so the gap does not matter.
static NOW: std::sync::LazyLock<Timestamp> = std::sync::LazyLock::new(Timestamp::now);

fn now() -> Timestamp {
    *NOW
}

fn instant(days_ago: i64) -> Timestamp {
    now()
        .checked_sub(SignedDuration::from_hours(24 * days_ago))
        .unwrap()
}

fn days_ago(days: i64) -> String {
    now()
        .checked_sub(SignedDuration::from_hours(24 * days))
        .unwrap()
        .to_string()
}

fn name(raw: &str) -> CanonicalPackageName {
    CanonicalPackageName::parse(raw, pnpr_package_name::Ecosystem::Npm).unwrap()
}

fn policy(exclude: &[&str]) -> Arc<ReleaseAgePolicy> {
    let exclude = exclude
        .iter()
        .map(ToString::to_string)
        .collect();
    Arc::new(ReleaseAgePolicy::new("npmjs", 3 * DAY, exclude).unwrap())
}

fn filter(exclude: &[&str]) -> ReleaseAgeFilter {
    ReleaseAgeFilter::new(policy(exclude), None)
}

/// `acme` with `1.0.0` (30 days old), `1.1.0` (10 days), `2.0.0-rc.1` (5
/// days), `2.0.0` (1 day) and `2.0.1-rc.0` (1 day).
fn packument() -> Value {
    let versions = ["1.0.0", "1.1.0", "2.0.0-rc.1", "2.0.0", "2.0.1-rc.0"];
    let ages = [30, 10, 5, 1, 1];
    let mut time = serde_json::Map::new();
    time.insert("created".to_string(), Value::String(days_ago(30)));
    time.insert("modified".to_string(), Value::String(days_ago(1)));
    for (version, age) in versions.iter().zip(ages) {
        time.insert((*version).to_string(), Value::String(days_ago(age)));
    }
    json!({
        "name": "acme",
        "dist-tags": { "latest": "2.0.0", "next": "2.0.1-rc.0", "v1": "1.1.0" },
        "versions": versions
            .iter()
            .map(|version| (version.to_string(), json!({ "name": "acme", "version": version })))
            .collect::<serde_json::Map<_, _>>(),
        "time": time,
    })
}

fn version_keys(doc: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = doc["versions"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

#[test]
fn hides_young_versions_and_moves_their_tags_by_the_shared_rule() {
    let mut doc = packument();

    let next_change = filter(&[]).apply(&mut doc, &name("acme"), None, now());

    assert_eq!(version_keys(&doc), ["1.0.0", "1.1.0", "2.0.0-rc.1"]);
    assert!(doc["time"].get("2.0.0").is_none());
    assert!(doc["time"].get("created").is_some());
    // The prerelease of the stable target's major outranks a lower major.
    assert_eq!(doc["dist-tags"]["latest"], "2.0.0-rc.1");
    assert_eq!(doc["dist-tags"]["next"], "2.0.0-rc.1");
    assert_eq!(doc["dist-tags"]["v1"], "1.1.0");
    let first_maturity = now()
        .checked_add(SignedDuration::from_hours(48))
        .unwrap();
    assert_eq!(next_change, Some(first_maturity));
}

#[test]
fn a_stable_version_of_the_major_outranks_a_higher_prerelease() {
    let version = |version: &str| json!({ "name": "acme", "version": version });
    let mut doc = json!({
        "name": "acme",
        "dist-tags": { "latest": "1.3.0" },
        "versions": {
            "1.1.0": version("1.1.0"),
            "1.2.0-beta.1": version("1.2.0-beta.1"),
            "1.3.0": version("1.3.0"),
        },
        "time": { "1.1.0": days_ago(30), "1.2.0-beta.1": days_ago(20), "1.3.0": days_ago(1) },
    });

    filter(&[]).apply(&mut doc, &name("acme"), None, now());

    assert_eq!(doc["dist-tags"]["latest"], "1.1.0");
}

#[test]
fn leaves_a_document_without_young_versions_alone() {
    let mut doc = packument();
    let original = doc.clone();
    let lenient = ReleaseAgeFilter::new(
        Arc::new(ReleaseAgePolicy::new("npmjs", Duration::from_mins(1), Vec::new()).unwrap()),
        None,
    );

    assert_eq!(lenient.apply(&mut doc, &name("acme"), None, now()), None);
    assert_eq!(doc, original);
}

#[test]
fn exclusions_exempt_versions_or_whole_packages() {
    let mut doc = packument();
    filter(&["acme@2.0.0"]).apply(&mut doc, &name("acme"), None, now());
    assert_eq!(version_keys(&doc), ["1.0.0", "1.1.0", "2.0.0", "2.0.0-rc.1"]);
    assert_eq!(doc["dist-tags"]["latest"], "2.0.0");

    let mut doc = packument();
    let original = doc.clone();
    assert_eq!(filter(&["acme"]).apply(&mut doc, &name("acme"), None, now()), None);
    assert_eq!(doc, original);
}

#[test]
fn a_version_without_a_publish_time_is_hidden() {
    let mut doc = packument();
    doc["time"]
        .as_object_mut()
        .unwrap()
        .remove("1.0.0");

    filter(&[]).apply(&mut doc, &name("acme"), None, now());

    assert_eq!(version_keys(&doc), ["1.1.0", "2.0.0-rc.1"]);
}

#[test]
fn the_exact_version_an_advisory_names_as_its_fix_is_exempt() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("GHSA-acme.json"),
        r#"{
          "id": "GHSA-acme",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "acme" },
            "ranges": [{ "type": "SEMVER", "events": [{ "introduced": "1.1.0" }, { "fixed": "2.0.0" }] }]
          }]
        }"#,
    )
    .unwrap();
    let osv = Arc::new(OsvIndex::load_from_path(dir.path()).unwrap());
    let mut doc = packument();

    filter(&[]).apply(&mut doc, &name("acme"), Some(&osv), now());

    // `2.0.1-rc.0` satisfies the advisory's `>=2.0.0` too, but only the
    // named fix is exempt.
    assert_eq!(version_keys(&doc), ["1.0.0", "1.1.0", "2.0.0", "2.0.0-rc.1"]);
}

#[test]
fn a_tag_never_moves_onto_a_version_an_advisory_covers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("GHSA-acme.json"),
        r#"{
          "id": "GHSA-acme",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "acme" },
            "versions": ["1.1.0"]
          }]
        }"#,
    )
    .unwrap();
    let osv = Arc::new(OsvIndex::load_from_path(dir.path()).unwrap());
    let mut doc = packument();
    doc["versions"]
        .as_object_mut()
        .unwrap()
        .remove("2.0.0-rc.1");

    filter(&[]).apply(&mut doc, &name("acme"), Some(&osv), now());

    assert_eq!(doc["dist-tags"]["latest"], "1.0.0");
}

/// A sighting under routing epoch 1.
fn seen(at: Timestamp, commit: Option<CommitMark>) -> Sighting {
    Sighting { at, commit, routing_epoch: 1 }
}

/// The mark of the `seq`th of consecutive stored documents.
#[expect(clippy::unnecessary_wraps, reason = "fills the optional commit mark of a sighting")]
fn commit(seq: u64) -> Option<CommitMark> {
    Some(CommitMark { process: 1, seq, previous: seq.checked_sub(1) })
}

fn history(observations: &[(&str, &str, i64)]) -> Vec<u8> {
    let mut history = DistTagHistory::default();
    for (seq, (tag, version, days)) in (1..).zip(observations) {
        let at = now()
            .checked_sub(SignedDuration::from_hours(24 * days))
            .unwrap();
        history.observe([(*tag, *version)], seen(at, commit(seq)));
    }
    serde_json::to_vec(&history).unwrap()
}

#[test]
fn recorded_history_spanning_the_cutoff_beats_the_shared_rule() {
    // `latest` pointed at 1.0.0 from day 20 to day 2: `1.1.0` was never
    // promoted, so the rule's pick would be wrong.
    let recorded =
        history(&[("latest", "1.0.0", 20), ("latest", "1.0.0", 2), ("latest", "2.0.0", 1)]);
    let filter = ReleaseAgeFilter::new(policy(&[]), Some(&recorded));
    let mut doc = packument();
    doc["versions"]
        .as_object_mut()
        .unwrap()
        .remove("2.0.0-rc.1");

    let next_change = filter.apply(&mut doc, &name("acme"), None, now());

    assert_eq!(doc["dist-tags"]["latest"], "1.0.0");
    // The run of 1.0.0 ends at day 2; three days later the cutoff leaves it.
    let run_ends = now()
        .checked_sub(SignedDuration::from_hours(48))
        .unwrap()
        .checked_add(SignedDuration::from_millis(1))
        .unwrap()
        .checked_add(SignedDuration::from_hours(72))
        .unwrap();
    assert!(next_change.is_some_and(|next| next <= run_ends), "{next_change:?}");
}

#[test]
fn a_gap_in_the_history_falls_back_to_the_shared_rule() {
    // Seen on day 20 only, then 2.0.0 on day 1: the cutoff (day 3) is in
    // a gap.
    let recorded = history(&[("latest", "1.0.0", 20), ("latest", "2.0.0", 1)]);
    let filter = ReleaseAgeFilter::new(policy(&[]), Some(&recorded));
    let mut doc = packument();
    doc["versions"]
        .as_object_mut()
        .unwrap()
        .remove("2.0.0-rc.1");

    filter.apply(&mut doc, &name("acme"), None, now());

    assert_eq!(doc["dist-tags"]["latest"], "1.1.0");
}

#[test]
fn the_cache_context_follows_the_policy_and_the_history() {
    let plain = filter(&[]).cache_context();
    assert_ne!(plain, filter(&["acme"]).cache_context());
    let recorded = history(&[("latest", "1.0.0", 20)]);
    assert_ne!(plain, ReleaseAgeFilter::new(policy(&[]), Some(&recorded)).cache_context());
}

#[test]
fn the_newer_run_answers_where_two_runs_meet() {
    let mut history = DistTagHistory::default();
    history.observe([("latest", "1.0.0")], seen(now(), commit(1)));
    history.observe([("latest", "2.0.0")], seen(now(), commit(2)));

    assert_eq!(history.target_at("latest", now()), Some("2.0.0"));
}

#[test]
fn history_skips_oversized_upstream_strings() {
    let mut history = DistTagHistory::default();
    let long = "x".repeat(200);
    history.observe(
        [("latest", "1.0.0"), (long.as_str(), "1.0.0"), ("next", long.as_str())],
        seen(now(), commit(1)),
    );

    assert_eq!(history.target_at("latest", now()), Some("1.0.0"));
    assert_eq!(history.target_at(&long, now()), None);
    assert_eq!(history.target_at("next", now()), None);
}

#[test]
fn an_advisory_fix_matches_with_or_without_build_metadata() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("GHSA-acme.json"),
        r#"{
          "id": "GHSA-acme",
          "affected": [{
            "package": { "ecosystem": "npm", "name": "acme" },
            "ranges": [{ "type": "SEMVER", "events": [{ "introduced": "1.1.0" }, { "fixed": "2.0.0+build.7" }] }]
          }]
        }"#,
    )
    .unwrap();
    let osv = Arc::new(OsvIndex::load_from_path(dir.path()).unwrap());
    let mut doc = packument();

    filter(&[]).apply(&mut doc, &name("acme"), Some(&osv), now());

    assert!(doc["versions"].get("2.0.0").is_some(), "{doc}");
}

#[test]
fn history_runs_extend_while_the_target_stays() {
    let mut history = DistTagHistory::default();
    let at = |days: i64| {
        now()
            .checked_sub(SignedDuration::from_hours(24 * days))
            .unwrap()
    };
    history.observe([("latest", "1.0.0")], seen(at(10), commit(1)));
    history.observe([("latest", "1.0.0")], seen(at(5), commit(2)));
    history.observe([("latest", "2.0.0")], seen(at(2), commit(3)));

    assert_eq!(history.target_at("latest", at(7)), Some("1.0.0"));
    assert_eq!(history.target_at("latest", at(3)), None);
    assert_eq!(history.target_at("latest", at(2)), Some("2.0.0"));
    assert_eq!(history.target_at("latest", at(11)), None);

    history.observe([("next", "3.0.0-rc.0")], seen(at(1), commit(4)));
    assert_eq!(history.target_at("latest", at(7)), None, "a removed tag is forgotten");
}

#[test]
fn an_unrecorded_document_breaks_the_run() {
    let mut history = DistTagHistory::default();
    let at = |days: i64| {
        now()
            .checked_sub(SignedDuration::from_hours(24 * days))
            .unwrap()
    };
    history.observe([("latest", "1.0.0")], seen(at(10), commit(1)));
    // The document stored as commit 2, which may have moved `latest`, was
    // never recorded.
    history.observe([("latest", "1.0.0")], seen(at(5), commit(3)));

    assert_eq!(history.target_at("latest", at(7)), None);
    assert_eq!(history.target_at("latest", at(5)), Some("1.0.0"));

    history.observe([("latest", "1.0.0")], seen(at(4), commit(3)));
    assert_eq!(history.target_at("latest", at(4)), Some("1.0.0"), "the same document again");
    history.observe([("latest", "1.0.0")], seen(at(3), None));
    assert_eq!(history.target_at("latest", at(3)), Some("1.0.0"));
    assert_eq!(history.target_at("latest", at(4)), Some("1.0.0"));
    assert_eq!(
        history.target_at("latest", at(3) - SignedDuration::from_hours(12)),
        None,
        "an untracked document starts a new run",
    );
}

#[test]
fn a_configuration_change_breaks_the_run() {
    let mut history = DistTagHistory::default();
    let at = |days: i64| {
        now()
            .checked_sub(SignedDuration::from_hours(24 * days))
            .unwrap()
    };
    history.observe([("latest", "1.0.0")], seen(at(10), commit(1)));
    let reloaded = Sighting { at: at(5), commit: commit(2), routing_epoch: 2 };
    history.observe([("latest", "1.0.0")], reloaded);

    assert_eq!(history.target_at("latest", at(7)), None);
}

#[test]
fn tarballs_of_young_versions_are_refused() {
    let policy = policy(&["acme@2.0.1"]);
    let acme = name("acme");

    assert!(ensure_release_age_allowed(&policy, &acme, "1.0.0", Some(instant(5)), None).is_ok());
    assert!(ensure_release_age_allowed(&policy, &acme, "2.0.1", Some(instant(1)), None).is_ok());
    let young = ensure_release_age_allowed(&policy, &acme, "2.0.0", Some(instant(1)), None);
    assert!(matches!(young, Err(RegistryError::ImmatureVersion { .. })), "{young:?}");
    let unknown = ensure_release_age_allowed(&policy, &acme, "2.0.0", None, None);
    let message = unknown.expect_err("a version without a publish time is refused").to_string();
    assert!(message.contains("no publish time"), "{message}");
}

/// A version that has a publish time is not reported as lacking one when its
/// maturity is past the latest time pnpr can represent.
#[test]
fn a_version_maturing_past_the_latest_time_is_never_served() {
    let policy = ReleaseAgePolicy::new("npmjs", 10_000 * 365 * DAY, Vec::new()).unwrap();
    let refused =
        ensure_release_age_allowed(&policy, &name("acme"), "1.0.0", Some(instant(1)), None);
    let message = refused.expect_err("the version is refused").to_string();
    assert!(message.contains("never served"), "{message}");
    assert!(!message.contains("no publish time"), "{message}");
}

#[test]
fn published_in_reads_one_time_entry() {
    let doc = serde_json::to_vec(&packument()).unwrap();
    assert_eq!(published_in(&doc, "1.0.0"), Some(instant(30)));
    let escaped = br#"{"time":{"1\u002e0.0":"2020-01-01T00:00:00\u005a"}}"#;
    assert_eq!(
        published_in(escaped, "1.0.0"),
        Some("2020-01-01T00:00:00Z".parse().unwrap()),
        "JSON escapes are decoded",
    );
    let duplicated =
        format!(r#"{{"time":{{"1.0.0":"{}","1.0.0":"{}"}}}}"#, days_ago(30), days_ago(1));
    assert_eq!(
        published_in(duplicated.as_bytes(), "1.0.0"),
        Some(instant(1)),
        "the last entry for a version wins, as in the document filter",
    );
    let invalid_then_valid = br#"{"time":{"1.0.0":7,"1.0.0":"2020-01-01T00:00:00Z"}}"#;
    assert_eq!(
        published_in(invalid_then_valid, "1.0.0"),
        Some("2020-01-01T00:00:00Z".parse().unwrap()),
    );
    let nested_then_valid =
        br#"{"time":{"1.0.0":[1,{"a":[2]}],"1.0.0":{"b":3},"1.0.0":"2020-01-01T00:00:00Z"}}"#;
    assert_eq!(
        published_in(nested_then_valid, "1.0.0"),
        Some("2020-01-01T00:00:00Z".parse().unwrap()),
    );
    let valid_then_invalid = br#"{"time":{"1.0.0":"2020-01-01T00:00:00Z","1.0.0":7}}"#;
    assert_eq!(
        published_in(valid_then_invalid, "1.0.0"),
        None,
        "a final invalid entry has no time",
    );
    let invalid = format!(r#"{{"time":{{"1.0.0":"{}"}}}}"#, "9".repeat(4096));
    assert_eq!(published_in(invalid.as_bytes(), "1.0.0"), None, "an invalid entry has no time");
    assert_eq!(published_in(&doc, "9.9.9"), None);
    assert_eq!(published_in(br#"{"name":"acme"}"#, "1.0.0"), None);
}
