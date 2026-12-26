use super::PickPolicy;
use pnpm_config::Config;

#[test]
fn reference_time_sets_the_resolution_cutoff() {
    let now = pnpm_time::parse_rfc3339("2026-01-02T00:00:00Z").expect("valid");
    let config =
        Config { minimum_release_age: Some(24 * 60), reference_time: Some(now), ..Config::new() };
    let policy = PickPolicy::from_config(&config).expect("derive pick policy");
    assert_eq!(policy.published_by, Some(now - jiff::SignedDuration::from_hours(24)));
}

/// An age whose cutoff precedes the earliest timestamp admits nothing, as a
/// lesser age that rejects every version does, rather than turning the
/// check off.
#[test]
fn an_age_past_the_earliest_timestamp_keeps_the_cutoff() {
    for minutes in [60 * 24 * 365 * 13_000, u64::MAX] {
        let config = Config { minimum_release_age: Some(minutes), ..Config::new() };
        let policy = PickPolicy::from_config(&config).expect("derive pick policy");
        assert_eq!(policy.published_by, Some(jiff::Timestamp::MIN), "minimumReleaseAge: {minutes}");
    }
}
