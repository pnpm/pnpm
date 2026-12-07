use super::{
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
    for timestamp in [Timestamp::MIN, Timestamp::MAX] {
        let expected = i64::try_from(timestamp.as_nanosecond().div_euclid(1_000_000)).unwrap();
        assert_eq!(unix_millis(timestamp), expected, "{timestamp}");
    }
}

#[test]
fn release_age_duration_rejects_overflow() {
    assert_eq!(duration_minutes(60).unwrap().as_secs(), 3600);
    assert_eq!(duration_minutes(-60).unwrap().as_secs(), -3600);
    let largest = i64::MAX / 60_000;
    assert_eq!(duration_minutes(largest), Some(SignedDuration::from_millis(largest * 60_000)));
    assert_eq!(duration_minutes(largest + 1), None);
    assert_eq!(duration_minutes(i64::MIN / 60_000 - 1), None);
    assert_eq!(duration_minutes(i64::MAX), None);
}

#[test]
fn release_cutoff_subtracts_the_age() {
    let now = at_nanosecond(1_700_000_000_000_000_000);
    assert_eq!(release_cutoff(now, 0), Some(now));
    assert_eq!(
        release_cutoff(now, 1440),
        Some(at_nanosecond(1_700_000_000_000_000_000 - 86_400_000_000_000)),
    );
}

#[test]
fn release_cutoff_is_none_exactly_before_the_earliest_timestamp() {
    let now = Timestamp::MIN
        .checked_add(SignedDuration::from_mins(2))
        .unwrap();
    assert_eq!(release_cutoff(now, 2), Some(Timestamp::MIN));
    assert_eq!(release_cutoff(now, 3), None);
    assert_eq!(release_cutoff(Timestamp::MAX, i64::MAX.unsigned_abs() / 60_000 + 1), None);
    assert_eq!(release_cutoff(Timestamp::MAX, u64::MAX), None);
}
