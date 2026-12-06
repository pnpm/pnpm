//! The spelling and the calendar the contracts are stated in.

use creusot_std::{
    logic::{
        Int,
        Seq,
    },
    macros::{
        logic,
        variant,
    },
};

/// Whether `input` has the length and the separators of
/// `YYYY-MM-DDTHH:MM:SS.sssZ`.
#[logic(open)]
pub fn has_layout(input: Seq<u8>) -> bool {
    pearlite! {
        input.len() == 24
            && input[4]@ == 45
            && input[7]@ == 45
            && input[10]@ == 84
            && input[13]@ == 58
            && input[16]@ == 58
            && input[19]@ == 46
            && input[23]@ == 90
    }
}

/// Whether every byte of `digits` is an ASCII digit.
#[logic(open)]
pub fn is_digits(digits: Seq<u8>) -> bool {
    pearlite! {
        forall<at> 0 <= at && at < digits.len() ==> 48 <= digits[at]@ && digits[at]@ <= 57
    }
}

/// The number `digits` spells in decimal.
#[logic(open)]
#[variant(digits.len())]
pub fn decimal_value(digits: Seq<u8>) -> Int {
    pearlite! {
        if digits.len() == 0 {
            0
        } else {
            decimal_value(digits.subsequence(0, digits.len() - 1)) * 10
                + digits[digits.len() - 1]@ - 48
        }
    }
}

/// Whether the bytes of `input` from `start` up to `end` are ASCII digits.
#[logic(open)]
pub fn is_digit_field(input: Seq<u8>, start: Int, end: Int) -> bool {
    pearlite! { is_digits(input.subsequence(start, end)) }
}

/// The number the bytes of `input` from `start` up to `end` spell.
#[logic(open)]
pub fn field(input: Seq<u8>, start: Int, end: Int) -> Int {
    pearlite! { decimal_value(input.subsequence(start, end)) }
}

/// Whether `year` has a 29 February in the proleptic Gregorian calendar.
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

/// Whether `day` of `month` exists in `year` of the proleptic Gregorian
/// calendar.
#[logic(open)]
pub fn is_date(year: Int, month: Int, day: Int) -> bool {
    pearlite! { 1 <= day && day <= days_in_month(year, month) }
}

/// The date after `day` of `month` in `year`.
#[logic(open)]
pub fn next_date(year: Int, month: Int, day: Int) -> (Int, Int, Int) {
    pearlite! {
        if day < days_in_month(year, month) {
            (year, month, day + 1)
        } else if month < 12 {
            (year, month + 1, 1)
        } else {
            (year + 1, 1, 1)
        }
    }
}

/// Days from 1970-01-01 to `day` of `month` in `year`, for a year from 0 on.
///
/// Years are counted from March, so that a leap day ends its year, and from
/// the year -400, so that no quantity is negative.
#[logic(open)]
pub fn days_since_unix_epoch(year: Int, month: Int, day: Int) -> Int {
    pearlite! {
        let march_year = if month <= 2 { year + 399 } else { year + 400 };
        let year_of_era = march_year % 400;
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        march_year / 400 * 146_097 + year_of_era * 365 + year_of_era / 4 - year_of_era / 100
            + day_of_year
            - 865_565
    }
}

/// Whether `input` spells, as `YYYY-MM-DDTHH:MM:SS.sssZ`, a date and a time
/// of day that exist, with no leap second.
#[logic(open)]
pub fn is_timestamp(input: Seq<u8>) -> bool {
    pearlite! {
        has_layout(input)
            && is_digit_field(input, 0, 4)
            && is_digit_field(input, 5, 7)
            && is_digit_field(input, 8, 10)
            && is_digit_field(input, 11, 13)
            && is_digit_field(input, 14, 16)
            && is_digit_field(input, 17, 19)
            && is_digit_field(input, 20, 23)
            && is_date(field(input, 0, 4), field(input, 5, 7), field(input, 8, 10))
            && field(input, 11, 13) <= 23
            && field(input, 14, 16) <= 59
            && field(input, 17, 19) <= 59
    }
}

/// Milliseconds from 1970-01-01T00:00:00.000Z to the time `input` spells.
#[logic(open)]
pub fn unix_millis(input: Seq<u8>) -> Int {
    pearlite! {
        days_since_unix_epoch(field(input, 0, 4), field(input, 5, 7), field(input, 8, 10))
            * 86_400_000
            + field(input, 11, 13) * 3_600_000
            + field(input, 14, 16) * 60_000
            + field(input, 17, 19) * 1_000
            + field(input, 20, 23)
    }
}
