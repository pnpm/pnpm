//! A reader for `YYYY-MM-DDTHH:MM:SS.sssZ`, the spelling in which
//! JavaScript's `Date#toISOString` writes a time in a year from 0 to 9999,
//! and in which the npm registry records publish times.
//!
//! Creusot proves, see `pnpm/VERIFICATION.md`, that no function here panics
//! or overflows, and that [`unix_millis`] returns `None` exactly when its
//! input does not spell a date and a time of day that exist, and otherwise
//! the milliseconds from 1970-01-01T00:00:00.000Z to that time. The `lemmas`
//! module proves the two facts that fix the count of days: 1970-01-01 is day
//! 0, and the date after any date is one day later.

#[cfg(creusot)]
pub mod lemmas;
#[cfg(creusot)]
pub mod logic;

#[cfg(creusot)]
use creusot_std::macros::{
    ensures,
    invariant,
    proof_assert,
    requires,
};
#[cfg(creusot)]
use logic::{
    decimal_value,
    is_digits,
};
#[cfg(creusot)]
use pnpm_creusot_models::calendar;

/// Milliseconds from 1970-01-01T00:00:00.000Z to the time `input` spells as
/// `YYYY-MM-DDTHH:MM:SS.sssZ`. `None` for any other spelling, for a date or a
/// time of day that does not exist, and for a second of `60`.
#[cfg_attr(creusot, ensures(match result {
    None => !logic::is_timestamp(input@),
    Some(millis) => logic::is_timestamp(input@) && millis@ == logic::unix_millis(input@),
}))]
#[must_use]
pub fn unix_millis(input: &[u8]) -> Option<i64> {
    if !has_layout(input) {
        return None;
    }
    let year = decimal(&input[0..4])?;
    let month = decimal(&input[5..7])?;
    let day = decimal(&input[8..10])?;
    let hour = decimal(&input[11..13])?;
    let minute = decimal(&input[14..16])?;
    let second = decimal(&input[17..19])?;
    let millisecond = decimal(&input[20..23])?;
    if !is_date(year, month, day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let millis_of_day = ((hour * 60 + minute) * 60 + second) * 1_000 + millisecond;
    Some(days_since_unix_epoch(year, month, day) * 86_400_000 + i64::from(millis_of_day))
}

#[cfg_attr(creusot, ensures(result == logic::has_layout(input@)))]
fn has_layout(input: &[u8]) -> bool {
    input.len() == 24
        && input[4] == b'-'
        && input[7] == b'-'
        && input[10] == b'T'
        && input[13] == b':'
        && input[16] == b':'
        && input[19] == b'.'
        && input[23] == b'Z'
}

/// The number `digits` spells in decimal, or `None` when one of them is not
/// an ASCII digit.
#[cfg_attr(creusot, requires(digits@.len() <= 4))]
#[cfg_attr(creusot, ensures(match result {
    None => !is_digits(digits@),
    Some(value) => is_digits(digits@) && value@ == decimal_value(digits@)
        && value@ < 10.pow(digits@.len()),
}))]
fn decimal(digits: &[u8]) -> Option<u32> {
    let mut value = 0;
    let mut at = 0;
    #[cfg_attr(creusot, invariant(at@ <= digits@.len()))]
    #[cfg_attr(creusot, invariant(forall<read> 0 <= read && read < at@
        ==> 48 <= digits@[read]@ && digits@[read]@ <= 57))]
    #[cfg_attr(creusot, invariant(value@ == decimal_value(digits@.subsequence(0, at@))))]
    #[cfg_attr(creusot, invariant(value@ < 10.pow(at@)))]
    while at < digits.len() {
        let digit = digits[at];
        if !digit.is_ascii_digit() {
            return None;
        }
        #[cfg(creusot)]
        proof_assert! {
            digits@.subsequence(0, at@ + 1).subsequence(0, at@).ext_eq(digits@.subsequence(0, at@))
        };
        value = value * 10 + u32::from(digit - b'0');
        at += 1;
    }
    #[cfg(creusot)]
    proof_assert! { digits@.subsequence(0, at@).ext_eq(digits@) };
    Some(value)
}

/// Whether `day` of `month` exists in `year` of the proleptic Gregorian
/// calendar.
#[cfg_attr(creusot, ensures(result == calendar::is_date(year@, month@, day@)))]
fn is_date(year: u32, month: u32, day: u32) -> bool {
    day != 0 && day <= days_in_month(year, month)
}

/// The number of days in `month` of `year`, or 0 for a month that does not
/// exist.
#[cfg_attr(creusot, ensures(result@ == calendar::days_in_month(year@, month@)))]
fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    }
}

/// The number of 1970-01-01 in the count of days from 1 March of the year
/// -400, which [`days_since_unix_epoch`] makes.
const UNIX_EPOCH_DAY: i64 = 865_565;

/// Days from 1970-01-01 to `day` of `month` in `year`. Years are counted from
/// March, so that a leap day ends its year, and from the year -400, so that
/// no quantity is negative.
#[cfg_attr(creusot, requires(year@ <= 9999 && calendar::is_date(year@, month@, day@)))]
#[cfg_attr(creusot, ensures(result@ == logic::days_since_unix_epoch(year@, month@, day@)))]
// The function computes the count in a `u32`, which gives this bound. It lets
// the overflow checks in `unix_millis` hold without the divisions of the logic
// function.
#[cfg_attr(creusot, ensures(-UNIX_EPOCH_DAY@ <= result@ && result@ <= u32::MAX@ - UNIX_EPOCH_DAY@))]
fn days_since_unix_epoch(year: u32, month: u32, day: u32) -> i64 {
    let march_year = if month <= 2 { year + 399 } else { year + 400 };
    let year_of_era = march_year % 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_number = march_year / 400 * 146_097 + year_of_era * 365 + year_of_era / 4
        - year_of_era / 100
        + day_of_year;
    i64::from(day_number) - UNIX_EPOCH_DAY
}

#[cfg(test)]
mod tests;
