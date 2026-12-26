use super::{
    ReleaseCutoff,
    duration_minutes,
    release_cutoff,
    unix_millis,
};
use jiff::{
    SignedDuration,
    Timestamp,
};

fn at_nanosecond(nanosecond: i128) -> Timestamp {
    Timestamp::from_nanosecond(nanosecond).expect("in jiff's range")
}

#[test]
fn unix_milliseconds_round_down_before_the_epoch() {
    assert_eq!(unix_millis(at_nanosecond(-1)), -1);
    assert_eq!(unix_millis(at_nanosecond(1)), 0);
    assert_eq!(unix_millis(at_nanosecond(-1_000_000)), -1);
    assert_eq!(unix_millis(at_nanosecond(-1_000_001)), -2);
}

#[test]
fn unix_milliseconds_cover_both_ends_of_the_range() {
    assert_eq!(unix_millis(Timestamp::MIN), -377_705_023_201_000);
    assert_eq!(unix_millis(Timestamp::MAX), 253_402_207_200_999);
}

#[test]
fn release_age_duration_rejects_overflow() {
    assert_eq!(duration_minutes(60).unwrap().as_secs(), 3600);
    assert_eq!(duration_minutes(-60).unwrap().as_secs(), -3600);
    let largest = i64::MAX / 60_000;
    assert_eq!(duration_minutes(largest).unwrap().as_secs(), 9_223_372_036_854_720);
    assert_eq!(duration_minutes(largest + 1), None);
    assert_eq!(duration_minutes(i64::MIN / 60_000 - 1), None);
    assert_eq!(duration_minutes(i64::MAX), None);
}

#[test]
fn release_cutoff_subtracts_the_age() {
    let now = at_nanosecond(1_700_000_000_000_000_000);
    assert_eq!(release_cutoff(now, 0), ReleaseCutoff::At(now));
    assert_eq!(
        release_cutoff(now, 1440),
        ReleaseCutoff::At(at_nanosecond(1_700_000_000_000_000_000 - 86_400_000_000_000)),
    );
}

#[test]
fn release_cutoff_is_before_earliest_exactly_before_the_earliest_timestamp() {
    let now = Timestamp::MIN
        .checked_add(SignedDuration::from_mins(2))
        .unwrap();
    assert_eq!(release_cutoff(now, 2), ReleaseCutoff::At(Timestamp::MIN));
    assert_eq!(release_cutoff(now, 3), ReleaseCutoff::BeforeEarliest);
    assert_eq!(
        release_cutoff(Timestamp::MAX, i64::MAX.unsigned_abs() / 60_000 + 1),
        ReleaseCutoff::BeforeEarliest,
    );
    assert_eq!(release_cutoff(Timestamp::MAX, u64::MAX), ReleaseCutoff::BeforeEarliest);
}

#[test]
fn a_cutoff_admits_up_to_and_including_its_instant() {
    let cutoff = ReleaseCutoff::At(at_nanosecond(0));
    assert!(cutoff.admits(Timestamp::MIN));
    assert!(cutoff.admits(at_nanosecond(0)));
    assert!(!cutoff.admits(at_nanosecond(1)));
}

#[test]
fn a_cutoff_before_the_earliest_timestamp_admits_nothing() {
    assert!(!ReleaseCutoff::BeforeEarliest.admits(Timestamp::MIN));
    assert!(!ReleaseCutoff::BeforeEarliest.admits(Timestamp::MAX));
}

#[test]
fn a_saturated_cutoff_is_its_instant_or_the_earliest_timestamp() {
    let now = at_nanosecond(1_700_000_000_000_000_000);
    assert_eq!(ReleaseCutoff::At(now).saturating_timestamp(), now);
    assert_eq!(ReleaseCutoff::BeforeEarliest.saturating_timestamp(), Timestamp::MIN);
}
