//! The proleptic Gregorian calendar, which counts the year before 1 as 0,
//! for contracts that take a year, a month and a day.

use creusot_std::{
    logic::Int,
    macros::logic,
};

/// Whether `year` has 29 February.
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

/// Whether `day` of `month` exists in `year`.
#[logic(open)]
pub fn is_date(year: Int, month: Int, day: Int) -> bool {
    pearlite! { 1 <= day && day <= days_in_month(year, month) }
}
