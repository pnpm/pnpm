//! What the day count means. 1970-01-01 is day 0, and the date after any
//! date counts one day more, which together fix the count of every date.

use crate::logic::{
    days_since_unix_epoch,
    next_date,
};
use creusot_std::{
    logic::Int,
    macros::{
        ensures,
        logic,
        requires,
    },
};
use pnpm_creusot_models::calendar::is_date;

/// 1970-01-01 is day 0.
#[logic]
#[ensures(days_since_unix_epoch(1970, 1, 1) == 0)]
pub fn unix_epoch_is_day_zero() {}

/// The date after a date exists and counts one day more.
#[logic]
#[requires(0 <= year && is_date(year, month, day))]
#[ensures(match next_date(year, month, day) {
    (next_year, next_month, next_day) => is_date(next_year, next_month, next_day)
        && days_since_unix_epoch(next_year, next_month, next_day)
            == days_since_unix_epoch(year, month, day) + 1,
})]
pub fn next_date_is_one_day_later(year: Int, month: Int, day: Int) {}
