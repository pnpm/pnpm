//! The contracts in `httpdate_model`.

use super::{
    config,
    system_time_nanos,
};
use jiff::civil::{
    Date,
    Weekday,
};
use proptest::prelude::*;
use std::time::{
    Duration,
    SystemTime,
    UNIX_EPOCH,
};

/// The end of `httpdate_model::is_http_date_nanos`, 10000-01-01T00:00:00Z.
const END_NANOS: i128 = 253_402_300_800_000_000_000;

/// `httpdate_model::is_http_date_nanos`.
fn is_http_date_nanos(nanos: i128) -> bool {
    (0..END_NANOS).contains(&nanos)
}

/// The time `nanos` nanoseconds after 1970-01-01T00:00:00Z.
fn time_after_epoch(nanos: i128) -> SystemTime {
    let seconds = u64::try_from(nanos / 1_000_000_000).unwrap();
    let subsecond = u32::try_from(nanos % 1_000_000_000).unwrap();
    UNIX_EPOCH + Duration::new(seconds, subsecond)
}

const MONTHS: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The full English name of `weekday`, which RFC 850 dates spell out.
fn weekday_name(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

/// A date in each of the three formats an HTTP date may take, with the
/// weekday it falls on, so that the parser checks the rest of it. A date
/// that does not exist is given a Monday.
fn http_date_texts(year: i16, month: i8, day: i8, time_of_day: (u8, u8, u8)) -> [String; 3] {
    let weekday = Date::new(year, month, day).map(Date::weekday).unwrap_or(Weekday::Monday);
    let long_weekday = weekday_name(weekday);
    let short_weekday = &long_weekday[..3];
    let month_name = MONTHS[usize::try_from(month - 1).unwrap()];
    let (hour, minute, second) = time_of_day;
    let clock = format!("{hour:02}:{minute:02}:{second:02}");
    [
        format!("{short_weekday}, {day:02} {month_name} {year:04} {clock} GMT"),
        format!("{long_weekday}, {day:02}-{month_name}-{:02} {clock} GMT", year % 100),
        format!("{short_weekday} {month_name} {day:>2} {clock} {year:04}"),
    ]
}

proptest! {
    #![proptest_config(config())]

    /// `fmt_http_date` has a precondition and no postcondition, so the test
    /// checks that it returns.
    #[test]
    fn fmt_http_date_returns_where_model_admits(
        nanos in prop_oneof![
            0..END_NANOS,
            Just(0),
            Just(END_NANOS - 1),
            0..2_000_000_000_i128,
            END_NANOS - 2_000_000_000..END_NANOS,
        ],
    ) {
        prop_assert!(is_http_date_nanos(nanos));
        httpdate::fmt_http_date(time_after_epoch(nanos));
    }

    /// The years reach below 1970, the first year the model admits.
    #[test]
    fn parse_http_date_matches_model(
        year in prop_oneof![0_i16..=9999, 1965_i16..=1975, 9990_i16..=9999],
        month in 1_i8..=12,
        day in 1_i8..=31,
        hour in prop_oneof![0_u8..24, Just(24)],
        minute in 0_u8..60,
        second in prop_oneof![0_u8..60, Just(60)],
        format in 0_usize..3,
    ) {
        let text = &http_date_texts(year, month, day, (hour, minute, second))[format];
        if let Ok(time) = httpdate::parse_http_date(text) {
            let nanos = system_time_nanos(time);
            prop_assert!(is_http_date_nanos(nanos), "{text}: {nanos}");
        }
    }
}

#[test]
fn parse_http_date_matches_model_at_the_edges() {
    let first_second = (1970, 1, 1, (0, 0, 0));
    let last_second = (9999, 12, 31, (23, 59, 59));
    let second_before_first = (1969, 12, 31, (23, 59, 59));
    for (year, month, day, time_of_day) in [first_second, last_second, second_before_first] {
        for text in http_date_texts(year, month, day, time_of_day) {
            if let Ok(time) = httpdate::parse_http_date(&text) {
                let nanos = system_time_nanos(time);
                assert!(is_http_date_nanos(nanos), "{text}: {nanos}");
            }
        }
    }
}
