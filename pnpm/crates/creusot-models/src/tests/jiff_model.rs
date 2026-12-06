//! The `jiff_model` contracts, each checked by running the jiff method and
//! computing what the contract states from the integers the model reads.

use super::config;
use jiff::{
    SignedDuration,
    Timestamp,
    civil::Date,
};
use proptest::prelude::*;

/// The value of `jiff_model::min_timestamp_nanos`.
const MIN_TIMESTAMP_NANOS: i128 = -377_705_023_201_000_000_000;
/// The value of `jiff_model::max_timestamp_nanos`.
const MAX_TIMESTAMP_NANOS: i128 = 253_402_207_200_999_999_999;
const NANOS_PER_SECOND: i128 = 1_000_000_000;
const NANOS_PER_MILLISECOND: i128 = 1_000_000;

/// `jiff_model::is_timestamp_nanos`.
fn is_timestamp_nanos(nanos: i128) -> bool {
    (MIN_TIMESTAMP_NANOS..=MAX_TIMESTAMP_NANOS).contains(&nanos)
}

/// `jiff_model::is_leap_year`.
fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// `jiff_model::days_in_month`.
fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    }
}

/// `jiff_model::is_date`.
fn is_date(year: i32, month: i32, day: i32) -> bool {
    (-9999..=9999).contains(&year) && 1 <= day && day <= days_in_month(year, month)
}

/// Nanoseconds from the Unix epoch, dense at both ends of the range a
/// [`Timestamp`] holds, past them, and around the epoch.
fn nanos_near_timestamp_range() -> impl Strategy<Value = i128> {
    let past_both_ends =
        MIN_TIMESTAMP_NANOS - 2 * NANOS_PER_SECOND..=MAX_TIMESTAMP_NANOS + 2 * NANOS_PER_SECOND;
    let start = MIN_TIMESTAMP_NANOS - 2..=MIN_TIMESTAMP_NANOS + 2;
    let end = MAX_TIMESTAMP_NANOS - 2..=MAX_TIMESTAMP_NANOS + 2;
    let epoch = -2 * NANOS_PER_SECOND..=2 * NANOS_PER_SECOND;
    prop_oneof![past_both_ends, start, end, epoch]
}

/// Nanoseconds a [`Timestamp`] holds, dense at both ends and around the
/// epoch.
fn nanos_in_timestamp_range() -> impl Strategy<Value = i128> {
    nanos_near_timestamp_range().prop_filter("a timestamp", |nanos| is_timestamp_nanos(*nanos))
}

/// Whole units of `nanos_per_unit` nanoseconds, dense where the range a
/// [`Timestamp`] holds ends.
fn units_near_timestamp_range(nanos_per_unit: i128) -> impl Strategy<Value = i64> {
    let min = i64::try_from(MIN_TIMESTAMP_NANOS / nanos_per_unit).unwrap();
    let max = i64::try_from(MAX_TIMESTAMP_NANOS / nanos_per_unit).unwrap();
    let anywhere = any::<i64>();
    let past_both_ends = min - 2..=max + 2;
    let start = min - 2..=min + 2;
    let end = max - 2..=max + 2;
    prop_oneof![anywhere, past_both_ends, start, end]
}

/// Nanoseconds a [`SignedDuration`] holds, dense at both ends and around
/// zero.
fn nanos_in_duration_range() -> impl Strategy<Value = i128> {
    let min = i128::from(i64::MIN) * NANOS_PER_SECOND - (NANOS_PER_SECOND - 1);
    let max = i128::from(i64::MAX) * NANOS_PER_SECOND + (NANOS_PER_SECOND - 1);
    let anywhere = min..=max;
    let start = min..=min + 2 * NANOS_PER_SECOND;
    let end = max - 2 * NANOS_PER_SECOND..=max;
    let zero = -2 * NANOS_PER_SECOND..=2 * NANOS_PER_SECOND;
    let between_timestamps =
        MIN_TIMESTAMP_NANOS - MAX_TIMESTAMP_NANOS..=MAX_TIMESTAMP_NANOS - MIN_TIMESTAMP_NANOS;
    prop_oneof![anywhere, start, end, zero, between_timestamps]
}

/// Minutes, dense where their milliseconds overflow an `i64` and around
/// zero.
fn minutes_near_overflow() -> impl Strategy<Value = i64> {
    let (min, max) = (i64::MIN / 60_000, i64::MAX / 60_000);
    let anywhere = any::<i64>();
    let start = min - 2..=min + 2;
    let end = max - 2..=max + 2;
    let zero = -2_i64..=2;
    prop_oneof![anywhere, start, end, zero]
}

fn timestamp_at(nanos: i128) -> Timestamp {
    Timestamp::from_nanosecond(nanos).expect("the strategy yields a timestamp")
}

fn duration_of(nanos: i128) -> SignedDuration {
    SignedDuration::try_from_nanos_i128(nanos).expect("the strategy yields a duration")
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn timestamp_from_second_matches_model(second in units_near_timestamp_range(NANOS_PER_SECOND)) {
        let nanos = i128::from(second) * NANOS_PER_SECOND;
        match Timestamp::from_second(second) {
            Ok(timestamp) => {
                prop_assert!(is_timestamp_nanos(nanos));
                prop_assert_eq!(timestamp.as_nanosecond(), nanos);
            }
            Err(_) => prop_assert!(!is_timestamp_nanos(nanos)),
        }
    }

    #[test]
    fn timestamp_from_millisecond_matches_model(
        millisecond in units_near_timestamp_range(NANOS_PER_MILLISECOND),
    ) {
        let nanos = i128::from(millisecond) * NANOS_PER_MILLISECOND;
        match Timestamp::from_millisecond(millisecond) {
            Ok(timestamp) => {
                prop_assert!(is_timestamp_nanos(nanos));
                prop_assert_eq!(timestamp.as_nanosecond(), nanos);
            }
            Err(_) => prop_assert!(!is_timestamp_nanos(nanos)),
        }
    }

    #[test]
    fn timestamp_from_nanosecond_matches_model(nanos in nanos_near_timestamp_range()) {
        match Timestamp::from_nanosecond(nanos) {
            Ok(timestamp) => {
                prop_assert!(is_timestamp_nanos(nanos));
                prop_assert_eq!(timestamp.as_nanosecond(), nanos);
            }
            Err(_) => prop_assert!(!is_timestamp_nanos(nanos)),
        }
    }

    #[test]
    fn timestamp_accessors_match_model(nanos in nanos_in_timestamp_range()) {
        let timestamp = timestamp_at(nanos);
        prop_assert!(is_timestamp_nanos(timestamp.as_nanosecond()));
        prop_assert_eq!(i128::from(timestamp.as_second()), nanos / NANOS_PER_SECOND);
        prop_assert_eq!(i128::from(timestamp.as_millisecond()), nanos / NANOS_PER_MILLISECOND);
        prop_assert_eq!(i128::from(timestamp.subsec_nanosecond()), nanos % NANOS_PER_SECOND);
    }

    #[test]
    fn timestamp_arithmetic_matches_model(nanos in nanos_in_timestamp_range(), offset in nanos_in_duration_range()) {
        let (timestamp, offset_duration) = (timestamp_at(nanos), duration_of(offset));
        match timestamp.checked_add(offset_duration) {
            Ok(sum) => {
                prop_assert!(is_timestamp_nanos(nanos + offset));
                prop_assert_eq!(sum.as_nanosecond(), nanos + offset);
            }
            Err(_) => prop_assert!(!is_timestamp_nanos(nanos + offset)),
        }
        match timestamp.checked_sub(offset_duration) {
            Ok(difference) => {
                prop_assert!(is_timestamp_nanos(nanos - offset));
                prop_assert_eq!(difference.as_nanosecond(), nanos - offset);
            }
            Err(_) => prop_assert!(!is_timestamp_nanos(nanos - offset)),
        }
    }

    #[test]
    fn duration_since_matches_model(later in nanos_in_timestamp_range(), earlier in nanos_in_timestamp_range()) {
        let elapsed = timestamp_at(later).duration_since(timestamp_at(earlier));
        prop_assert_eq!(elapsed.as_nanos(), later - earlier);
    }

    #[test]
    fn signed_duration_constructors_match_model(units in any::<i64>()) {
        let units_wide = i128::from(units);
        prop_assert_eq!(SignedDuration::from_secs(units).as_nanos(), units_wide * NANOS_PER_SECOND);
        prop_assert_eq!(
            SignedDuration::from_millis(units).as_nanos(),
            units_wide * NANOS_PER_MILLISECOND,
        );
        let mins = units / 60;
        prop_assert_eq!(
            SignedDuration::from_mins(mins).as_nanos(),
            i128::from(mins) * 60 * NANOS_PER_SECOND,
        );
        let hours = units / 3_600;
        prop_assert_eq!(
            SignedDuration::from_hours(hours).as_nanos(),
            i128::from(hours) * 3_600 * NANOS_PER_SECOND,
        );
    }

    #[test]
    fn signed_duration_accessors_match_model(nanos in nanos_in_duration_range()) {
        let duration = duration_of(nanos);
        prop_assert_eq!(duration.as_nanos(), nanos);
        prop_assert_eq!(duration.as_millis(), nanos / NANOS_PER_MILLISECOND);
        prop_assert_eq!(i128::from(duration.as_secs()), nanos / NANOS_PER_SECOND);
        if nanos / NANOS_PER_SECOND != i128::from(i64::MIN) {
            prop_assert_eq!(duration.abs().as_nanos(), nanos.abs());
        }
    }

    /// [`pnpm_time::unix_millis`] returns what the postcondition of its
    /// copy in `theorems.rs` states, so a change to the function that the
    /// copy does not follow fails here.
    #[test]
    fn pnpm_time_unix_millis_matches_its_proved_copy(nanos in nanos_in_timestamp_range()) {
        let millis = pnpm_time::unix_millis(timestamp_at(nanos));
        prop_assert_eq!(i128::from(millis), nanos.div_euclid(NANOS_PER_MILLISECOND));
    }

    /// [`pnpm_time::duration_minutes`] returns what the postcondition of its
    /// copy in `theorems.rs` states, so a change to the function that the
    /// copy does not follow fails here.
    #[test]
    fn pnpm_time_duration_minutes_matches_its_proved_copy(minutes in minutes_near_overflow()) {
        let millis = i128::from(minutes) * 60_000;
        let fits = (i128::from(i64::MIN)..=i128::from(i64::MAX)).contains(&millis);
        match pnpm_time::duration_minutes(minutes) {
            None => prop_assert!(!fits),
            Some(duration) => {
                prop_assert!(fits);
                prop_assert_eq!(duration.as_nanos(), i128::from(minutes) * 60 * NANOS_PER_SECOND);
            }
        }
    }
}

/// The ends of the range [`Timestamp`] holds are `jiff_model`'s.
#[test]
fn timestamp_range_matches_model_at_both_ends() {
    assert_eq!(Timestamp::MIN.as_nanosecond(), MIN_TIMESTAMP_NANOS);
    assert_eq!(Timestamp::MAX.as_nanosecond(), MAX_TIMESTAMP_NANOS);
}

/// `from_mins` and `from_hours` accept every count their preconditions
/// admit, up to the largest.
#[test]
fn signed_duration_from_mins_and_hours_hold_at_the_edges() {
    for mins in [i64::MIN / 60, i64::MAX / 60] {
        assert_eq!(
            SignedDuration::from_mins(mins).as_nanos(),
            i128::from(mins) * 60 * NANOS_PER_SECOND,
        );
    }
    for hours in [i64::MIN / 3_600, i64::MAX / 3_600] {
        assert_eq!(
            SignedDuration::from_hours(hours).as_nanos(),
            i128::from(hours) * 3_600 * NANOS_PER_SECOND,
        );
    }
}

/// [`Date::new`] accepts `year`, `month` and `day` exactly when
/// [`is_date`] holds of them, and the accessors of the date it makes return
/// them, so the accessors' results satisfy [`is_date`] as `date_exists`
/// states.
fn assert_date_new_matches_model(year: i16, month: i8, day: i8) {
    let expected = is_date(year.into(), month.into(), day.into());
    match Date::new(year, month, day) {
        Ok(date) => {
            assert!(expected, "{year} {month} {day}");
            let read_back = (date.year(), date.month(), date.day());
            assert_eq!(read_back, (year, month, day));
        }
        Err(_) => assert!(!expected, "{year} {month} {day}"),
    }
}

/// [`Date::new`] matches `jiff_model` on every year from -10000 to 10000,
/// every month from -1 to 13 and every day from -1 to 32.
#[test]
fn date_new_matches_model_on_every_year_month_and_day() {
    for year in -10_000_i16..=10_000 {
        for month in -1_i8..=13 {
            for day in -1_i8..=32 {
                assert_date_new_matches_model(year, month, day);
            }
        }
    }
}
