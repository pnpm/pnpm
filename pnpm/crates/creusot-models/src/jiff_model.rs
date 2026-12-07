//! The [`jiff`] methods that compute with times, stated over numbers: a
//! [`Timestamp`] is the nanoseconds since 1970-01-01T00:00:00Z, a
//! [`SignedDuration`] is a length in nanoseconds, and a [`Date`] is a year, a
//! month and a day of the proleptic Gregorian calendar.
//!
//! The orphan rule forbids a `View` impl for a jiff type in this crate, so
//! each type has an opaque logic function instead, such as
//! [`timestamp_nanos`], and the contracts relate the methods through it.
//!
//! No test runs these methods. Each contract was checked against the
//! running method when it was written. Check it again when changing it, and
//! when upgrading jiff.
//!
//! These contracts leave out the jiff functions that read the system, such
//! as [`Timestamp::now`] and [`TimeZone::system`](jiff::tz::TimeZone::system),
//! and the ones that parse or print text. A contract for a parser would
//! have to state its grammar.

use crate::system_time_model::system_time_nanos;
use creusot_std::{
    logic::Int,
    macros::{
        ensures,
        extern_spec,
        logic,
        requires,
        trusted,
    },
};
use jiff::{
    Error,
    SignedDuration,
    Timestamp,
    TimestampArithmetic,
    civil::Date,
};
use std::time::SystemTime;

/// The nanoseconds from 1970-01-01T00:00:00Z to `timestamp`, negative
/// before it.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn timestamp_nanos(timestamp: Timestamp) -> Int {
    dead
}

/// The nanoseconds from the Unix epoch to [`Timestamp::MIN`],
/// -009999-01-02T01:59:59Z.
#[logic(open)]
pub fn min_timestamp_nanos() -> Int {
    pearlite! { -377_705_023_201_000_000_000 }
}

/// The nanoseconds from the Unix epoch to [`Timestamp::MAX`],
/// 9999-12-30T22:00:00.999999999Z.
#[logic(open)]
pub fn max_timestamp_nanos() -> Int {
    pearlite! { 253_402_207_200_999_999_999 }
}

/// Whether a [`Timestamp`] holds the time `nanos` nanoseconds from the Unix
/// epoch.
#[logic(open)]
pub fn is_timestamp_nanos(nanos: Int) -> bool {
    pearlite! { min_timestamp_nanos() <= nanos && nanos <= max_timestamp_nanos() }
}

/// Every [`Timestamp`] lies from [`Timestamp::MIN`] to [`Timestamp::MAX`],
/// which jiff documents as the minimum and the maximum representable
/// timestamps.
#[trusted]
#[logic]
#[ensures(is_timestamp_nanos(timestamp_nanos(timestamp)))]
pub fn timestamp_range(timestamp: Timestamp) {}

/// The length of `duration` in nanoseconds, negative for a negative
/// duration.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn duration_nanos(duration: SignedDuration) -> Int {
    dead
}

/// A duration that jiff adds to a [`Timestamp`]: the arguments the
/// [`Timestamp`] arithmetic contracts here are specified for.
///
/// The trait is sealed. An impl outside this crate could convert to one
/// [`TimestampArithmetic`] and report another length, and the trusted
/// contracts would then state what jiff does not do.
pub trait TimestampOffset: sealed::Sealed {
    /// The length of the duration in nanoseconds.
    #[logic]
    fn offset_nanos(self) -> Int;
}

mod sealed {
    use jiff::SignedDuration;

    /// The types [`super::TimestampOffset`] is implemented for.
    pub trait Sealed {}

    impl Sealed for SignedDuration {}
}

impl TimestampOffset for SignedDuration {
    #[logic(open)]
    fn offset_nanos(self) -> Int {
        pearlite! { duration_nanos(self) }
    }
}

/// The year of `date`.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn date_year(date: Date) -> Int {
    dead
}

/// The month of `date`, from 1 for January.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn date_month(date: Date) -> Int {
    dead
}

/// The day of the month of `date`, from 1.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn date_day(date: Date) -> Int {
    dead
}

/// Whether `year` has 29 February in the proleptic Gregorian calendar, which
/// counts the year before 1 as 0.
#[logic(open)]
pub fn is_leap_year(year: Int) -> bool {
    pearlite! { year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) }
}

/// The number of days in `month` of `year`, or 0 for a month that does not
/// exist.
#[logic(open)]
pub fn days_in_month(year: Int, month: Int) -> Int {
    pearlite! {
        if month == 2 {
            if is_leap_year(year) { 29 } else { 28 }
        } else if month == 4 || month == 6 || month == 9 || month == 11 {
            30
        } else if 1 <= month && month <= 12 {
            31
        } else {
            0
        }
    }
}

/// Whether a [`Date`] holds `day` of `month` in `year`: the date exists, and
/// the year is from -9999 to 9999.
#[logic(open)]
pub fn is_date(year: Int, month: Int, day: Int) -> bool {
    pearlite! {
        -9999 <= year && year <= 9999 && 1 <= day && day <= days_in_month(year, month)
    }
}

/// Every [`Date`] holds a date that [`is_date`] accepts, as jiff documents:
/// each [`Date`] is a valid Gregorian date, and [`Date::year`] returns a
/// year from -9999 to 9999.
#[trusted]
#[logic]
#[ensures(is_date(date_year(date), date_month(date), date_day(date)))]
pub fn date_exists(date: Date) {}

extern_spec! {
    impl Timestamp {
        #[ensures(match result {
            Ok(timestamp) => timestamp_nanos(timestamp) == second@ * 1_000_000_000,
            Err(_) => !is_timestamp_nanos(second@ * 1_000_000_000),
        })]
        fn from_second(second: i64) -> Result<Timestamp, Error>;

        #[ensures(match result {
            Ok(timestamp) => timestamp_nanos(timestamp) == millisecond@ * 1_000_000,
            Err(_) => !is_timestamp_nanos(millisecond@ * 1_000_000),
        })]
        fn from_millisecond(millisecond: i64) -> Result<Timestamp, Error>;

        #[ensures(match result {
            Ok(timestamp) => timestamp_nanos(timestamp) == nanosecond@,
            Err(_) => !is_timestamp_nanos(nanosecond@),
        })]
        fn from_nanosecond(nanosecond: i128) -> Result<Timestamp, Error>;

        #[ensures(result@ == timestamp_nanos(self) / 1_000_000_000)]
        fn as_second(self) -> i64;

        #[ensures(result@ == timestamp_nanos(self) / 1_000_000)]
        fn as_millisecond(self) -> i64;

        #[ensures(result@ == timestamp_nanos(self))]
        fn as_nanosecond(self) -> i128;

        #[ensures(result@ == timestamp_nanos(self) % 1_000_000_000)]
        fn subsec_nanosecond(self) -> i32;

        #[ensures(match result {
            Ok(timestamp) => timestamp_nanos(timestamp)
                == timestamp_nanos(self) + duration.offset_nanos(),
            Err(_) => !is_timestamp_nanos(timestamp_nanos(self) + duration.offset_nanos()),
        })]
        fn checked_add<Offset: Into<TimestampArithmetic>>(
            self,
            duration: Offset,
        ) -> Result<Timestamp, Error>
            where Offset: TimestampOffset;

        #[ensures(match result {
            Ok(timestamp) => timestamp_nanos(timestamp)
                == timestamp_nanos(self) - duration.offset_nanos(),
            Err(_) => !is_timestamp_nanos(timestamp_nanos(self) - duration.offset_nanos()),
        })]
        fn checked_sub<Offset: Into<TimestampArithmetic>>(
            self,
            duration: Offset,
        ) -> Result<Timestamp, Error>
            where Offset: TimestampOffset;

        #[ensures(duration_nanos(result) == timestamp_nanos(self) - timestamp_nanos(other))]
        fn duration_since(self, other: Timestamp) -> SignedDuration;
    }

    impl SignedDuration {
        #[ensures(duration_nanos(result) == secs@ * 1_000_000_000)]
        fn from_secs(secs: i64) -> SignedDuration;

        #[ensures(duration_nanos(result) == millis@ * 1_000_000)]
        fn from_millis(millis: i64) -> SignedDuration;

        #[requires(i64::MIN@ <= mins@ * 60 && mins@ * 60 <= i64::MAX@)]
        #[ensures(duration_nanos(result) == mins@ * 60_000_000_000)]
        fn from_mins(mins: i64) -> SignedDuration;

        #[requires(i64::MIN@ <= hours@ * 3_600 && hours@ * 3_600 <= i64::MAX@)]
        #[ensures(duration_nanos(result) == hours@ * 3_600_000_000_000)]
        fn from_hours(hours: i64) -> SignedDuration;

        #[ensures(result@ == duration_nanos(*self) / 1_000_000_000)]
        fn as_secs(&self) -> i64;

        #[ensures(result@ == duration_nanos(*self) / 1_000_000)]
        fn as_millis(&self) -> i128;

        #[ensures(result@ == duration_nanos(*self))]
        fn as_nanos(&self) -> i128;

        #[requires(duration_nanos(self) / 1_000_000_000 != i64::MIN@)]
        #[ensures(duration_nanos(result)
            == if duration_nanos(self) < 0 { -duration_nanos(self) } else { duration_nanos(self) })]
        fn abs(self) -> SignedDuration;
    }

    // A platform's `SystemTime` may count in units coarser than a
    // nanosecond, as Windows' 100 ns do, so the conversion rounds toward the
    // epoch.
    impl TryFrom<Timestamp> for SystemTime {
        #[ensures(match result {
            Ok(system_time) => 0 <= timestamp_nanos(time) ==> 0 <= system_time_nanos(system_time)
                && system_time_nanos(system_time) <= timestamp_nanos(time),
            Err(_) => timestamp_nanos(time) < 0,
        })]
        fn try_from(time: Timestamp) -> Result<SystemTime, Error>;
    }

    impl Date {
        #[ensures(match result {
            Ok(date) => is_date(year@, month@, day@) && date_year(date) == year@
                && date_month(date) == month@ && date_day(date) == day@,
            Err(_) => !is_date(year@, month@, day@),
        })]
        fn new(year: i16, month: i8, day: i8) -> Result<Date, Error>;

        #[ensures(result@ == date_year(self))]
        fn year(self) -> i16;

        #[ensures(result@ == date_month(self))]
        fn month(self) -> i8;

        #[ensures(result@ == date_day(self))]
        fn day(self) -> i8;
    }
}
