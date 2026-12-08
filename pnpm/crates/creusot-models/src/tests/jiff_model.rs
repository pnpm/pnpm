//! The contracts in `jiff_model`. Each opaque logic function there reads as
//! the jiff getter whose contract states it: `timestamp_nanos` as
//! `Timestamp::as_nanosecond`, `duration_nanos` as `SignedDuration::as_nanos`,
//! and `date_year`, `date_month` and `date_day` as `Date::year`,
//! `Date::month` and `Date::day`.

use super::{
    config,
    system_time_nanos,
};
use jiff::{
    SignedDuration,
    Timestamp,
    civil::Date,
};
use proptest::{
    prelude::*,
    sample::select,
};
use std::time::SystemTime;

/// `jiff_model::min_timestamp_nanos`.
const MIN_TIMESTAMP_NANOS: i128 = -377_705_023_201_000_000_000;

/// `jiff_model::max_timestamp_nanos`.
const MAX_TIMESTAMP_NANOS: i128 = 253_402_207_200_999_999_999;

/// `jiff_model::is_timestamp_nanos`.
fn is_timestamp_nanos(nanos: i128) -> bool {
    (MIN_TIMESTAMP_NANOS..=MAX_TIMESTAMP_NANOS).contains(&nanos)
}

/// `jiff_model::is_leap_year`.
fn is_leap_year(year: i128) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// `jiff_model::days_in_month`.
fn days_in_month(year: i128, month: i128) -> i128 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    }
}

/// `jiff_model::is_date`.
fn is_date(year: i128, month: i128, day: i128) -> bool {
    (-9999..=9999).contains(&year) && 1 <= day && day <= days_in_month(year, month)
}

/// Whether `Date::new(year, month, day)` meets its contract.
fn date_new_meets_contract(year: i16, month: i8, day: i8) -> bool {
    let exists = is_date(year.into(), month.into(), day.into());
    match Date::new(year, month, day) {
        Ok(date) => exists && date.year() == year && date.month() == month && date.day() == day,
        Err(_) => !exists,
    }
}

fn timestamp_at(nanos: i128) -> Timestamp {
    Timestamp::from_nanosecond(nanos).unwrap()
}

/// Nanoseconds that a [`Timestamp`] holds, many of them at or within two
/// seconds of an end of the range or of the Unix epoch.
fn timestamp_nanos_in_range() -> impl Strategy<Value = i128> {
    let anywhere = MIN_TIMESTAMP_NANOS..=MAX_TIMESTAMP_NANOS;
    let ends = select(vec![MIN_TIMESTAMP_NANOS, MAX_TIMESTAMP_NANOS]);
    let near_min = MIN_TIMESTAMP_NANOS..=MIN_TIMESTAMP_NANOS + 2_000_000_000;
    let near_max = MAX_TIMESTAMP_NANOS - 2_000_000_000..=MAX_TIMESTAMP_NANOS;
    let near_epoch = -2_000_000_000_i128..=2_000_000_000;
    prop_oneof![anywhere, ends, near_min, near_max, near_epoch]
}

/// Nanoseconds within the range, one nanosecond or up to two seconds
/// outside it, or far outside it.
fn timestamp_nanos_anywhere() -> impl Strategy<Value = i128> {
    let in_range = timestamp_nanos_in_range();
    let just_outside = select(vec![MIN_TIMESTAMP_NANOS - 1, MAX_TIMESTAMP_NANOS + 1]);
    let near_below = MIN_TIMESTAMP_NANOS - 2_000_000_000..MIN_TIMESTAMP_NANOS;
    let near_above = MAX_TIMESTAMP_NANOS + 1..=MAX_TIMESTAMP_NANOS + 2_000_000_000;
    let far_below = MIN_TIMESTAMP_NANOS * 2..MIN_TIMESTAMP_NANOS;
    let far_above = MAX_TIMESTAMP_NANOS + 1..=MAX_TIMESTAMP_NANOS * 2;
    prop_oneof![in_range, just_outside, near_below, near_above, far_below, far_above]
}

/// Counts of a unit `unit_nanos` nanoseconds long, many of them within three
/// units of where a timestamp of that many units leaves the range.
fn unit_counts(unit_nanos: i128) -> impl Strategy<Value = i64> {
    let first = i64::try_from(MIN_TIMESTAMP_NANOS / unit_nanos).unwrap();
    let last = i64::try_from(MAX_TIMESTAMP_NANOS / unit_nanos).unwrap();
    let anything = any::<i64>();
    let near_first = first - 3..=first + 3;
    let near_last = last - 3..=last + 3;
    let near_zero = -3_i64..=3;
    prop_oneof![anything, near_first, near_last, near_zero]
}

/// Nanoseconds that a [`SignedDuration`] holds, many of them at or within
/// three seconds of an end of its range or of zero.
fn duration_nanos_in_range() -> impl Strategy<Value = i128> {
    let min = SignedDuration::MIN.as_nanos();
    let max = SignedDuration::MAX.as_nanos();
    let anywhere = min..=max;
    let ends = select(vec![min, max]);
    let near_min = min..=min + 3_000_000_000;
    let near_max = max - 3_000_000_000..=max;
    let near_zero = -3_000_000_000_i128..=3_000_000_000;
    prop_oneof![anywhere, ends, near_min, near_max, near_zero]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn from_second_matches_model(second in unit_counts(1_000_000_000)) {
        let nanos = i128::from(second) * 1_000_000_000;
        match Timestamp::from_second(second) {
            Ok(timestamp) => prop_assert_eq!(timestamp.as_nanosecond(), nanos),
            Err(_) => prop_assert!(!is_timestamp_nanos(nanos)),
        }
    }

    #[test]
    fn from_millisecond_matches_model(millisecond in unit_counts(1_000_000)) {
        let nanos = i128::from(millisecond) * 1_000_000;
        match Timestamp::from_millisecond(millisecond) {
            Ok(timestamp) => prop_assert_eq!(timestamp.as_nanosecond(), nanos),
            Err(_) => prop_assert!(!is_timestamp_nanos(nanos)),
        }
    }

    #[test]
    fn from_nanosecond_matches_model(nanos in timestamp_nanos_anywhere()) {
        match Timestamp::from_nanosecond(nanos) {
            Ok(timestamp) => prop_assert_eq!(timestamp.as_nanosecond(), nanos),
            Err(_) => prop_assert!(!is_timestamp_nanos(nanos)),
        }
    }

    #[test]
    fn timestamp_getters_match_model(nanos in timestamp_nanos_in_range()) {
        let timestamp = timestamp_at(nanos);
        prop_assert_eq!(i128::from(timestamp.as_second()), nanos / 1_000_000_000);
        prop_assert_eq!(i128::from(timestamp.as_millisecond()), nanos / 1_000_000);
        prop_assert_eq!(timestamp.as_nanosecond(), nanos);
        prop_assert_eq!(i128::from(timestamp.subsec_nanosecond()), nanos % 1_000_000_000);
    }

    /// The duration is the gap to a second timestamp drawn near the ends of
    /// the range, so that both outcomes of each method occur.
    #[test]
    fn checked_add_and_sub_match_model(
        start in timestamp_nanos_in_range(),
        end in timestamp_nanos_anywhere(),
    ) {
        let timestamp = timestamp_at(start);
        let gap = SignedDuration::from_nanos_i128(end - start);
        match timestamp.checked_add(gap) {
            Ok(sum) => prop_assert_eq!(sum.as_nanosecond(), end),
            Err(_) => prop_assert!(!is_timestamp_nanos(end)),
        }
        let back = start - (end - start);
        match timestamp.checked_sub(gap) {
            Ok(difference) => prop_assert_eq!(difference.as_nanosecond(), back),
            Err(_) => prop_assert!(!is_timestamp_nanos(back), "{back}"),
        }
    }

    #[test]
    fn duration_since_matches_model(
        later in timestamp_nanos_in_range(),
        earlier in timestamp_nanos_in_range(),
    ) {
        let gap = timestamp_at(later).duration_since(timestamp_at(earlier));
        prop_assert_eq!(gap.as_nanos(), later - earlier);
    }

    #[test]
    fn duration_from_secs_and_millis_match_model(count in any::<i64>()) {
        prop_assert_eq!(SignedDuration::from_secs(count).as_nanos(), i128::from(count) * 1_000_000_000);
        prop_assert_eq!(SignedDuration::from_millis(count).as_nanos(), i128::from(count) * 1_000_000);
    }

    /// The range is every count of minutes whose seconds fit in an `i64`,
    /// which is what the precondition admits.
    #[test]
    fn duration_from_mins_matches_model(
        mins in prop_oneof![i64::MIN / 60..=i64::MAX / 60, Just(i64::MIN / 60), Just(i64::MAX / 60)],
    ) {
        prop_assert_eq!(SignedDuration::from_mins(mins).as_nanos(), i128::from(mins) * 60_000_000_000);
    }

    /// The range is every count of hours whose seconds fit in an `i64`,
    /// which is what the precondition admits.
    #[test]
    fn duration_from_hours_matches_model(
        hours in prop_oneof![
            i64::MIN / 3_600..=i64::MAX / 3_600,
            Just(i64::MIN / 3_600),
            Just(i64::MAX / 3_600),
        ],
    ) {
        prop_assert_eq!(SignedDuration::from_hours(hours).as_nanos(), i128::from(hours) * 3_600_000_000_000);
    }

    #[test]
    fn duration_getters_match_model(nanos in duration_nanos_in_range()) {
        let duration = SignedDuration::from_nanos_i128(nanos);
        prop_assert_eq!(i128::from(duration.as_secs()), nanos / 1_000_000_000);
        prop_assert_eq!(duration.as_millis(), nanos / 1_000_000);
        prop_assert_eq!(duration.as_nanos(), nanos);
        if nanos / 1_000_000_000 != i128::from(i64::MIN) {
            prop_assert_eq!(duration.abs().as_nanos(), nanos.abs());
        }
    }

    #[test]
    fn system_time_conversion_matches_model(nanos in timestamp_nanos_in_range()) {
        match SystemTime::try_from(timestamp_at(nanos)) {
            Ok(time) => {
                let converted = system_time_nanos(time);
                prop_assert!(nanos < 0 || (0 <= converted && converted <= nanos), "{converted}");
            }
            Err(_) => prop_assert!(nanos < 0),
        }
    }

    #[test]
    fn date_new_matches_model(
        year in prop_oneof![any::<i16>(), -10_001_i16..=10_001],
        month in prop_oneof![any::<i8>(), -1_i8..=13],
        day in prop_oneof![any::<i8>(), -1_i8..=32],
    ) {
        prop_assert!(date_new_meets_contract(year, month, day));
    }
}

/// `jiff_model::timestamp_range` rests on jiff documenting
/// `Timestamp::MIN` and `Timestamp::MAX` as the bounds of every timestamp.
#[test]
fn timestamp_bounds_match_model() {
    assert_eq!(Timestamp::MIN.as_nanosecond(), MIN_TIMESTAMP_NANOS);
    assert_eq!(Timestamp::MAX.as_nanosecond(), MAX_TIMESTAMP_NANOS);
}

/// `jiff_model::date_exists` rests on jiff documenting every [`Date`] as a
/// Gregorian date from `Date::MIN` to `Date::MAX`.
#[test]
fn date_bounds_match_model() {
    for date in [Date::MIN, Date::MAX] {
        let (year, month, day) = (date.year(), date.month(), date.day());
        assert!(is_date(year.into(), month.into(), day.into()), "{date}");
    }
    assert_eq!(Date::MIN.year(), -9999);
    assert_eq!(Date::MAX.year(), 9999);
}

/// Years where the leap-year rule changes and where the range ends, with
/// every month and day around the valid ones.
#[test]
fn date_new_matches_model_at_edge_years() {
    let years = [
        i16::MIN,
        -10_000,
        -9999,
        -9998,
        -400,
        -100,
        -4,
        -1,
        0,
        1,
        4,
        100,
        400,
        1900,
        2000,
        9999,
        10_000,
        i16::MAX,
    ];
    for year in years {
        for month in -1..=13 {
            for day in -1..=32 {
                assert!(date_new_meets_contract(year, month, day), "{year}-{month}-{day}");
            }
        }
    }
}
