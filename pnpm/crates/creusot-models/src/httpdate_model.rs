//! The [`httpdate`] functions that convert between a [`SystemTime`] and the
//! text of an HTTP date.
//!
//! [`fmt_http_date`](httpdate::fmt_http_date) formats a time from 1970 to
//! the end of 9999 and panics on any other, and
//! [`parse_http_date`](httpdate::parse_http_date) returns no other.
//!
//! No test runs these functions. Each contract was checked against the
//! function's source when it was written. Check it again when changing it, and
//! when upgrading httpdate.

use crate::system_time_model::system_time_nanos;
use creusot_std::{
    logic::Int,
    macros::{
        ensures,
        extern_spec,
        logic,
        requires,
    },
};
use httpdate::Error;
use std::time::SystemTime;

/// Whether [`httpdate`] formats the time `nanos` nanoseconds from
/// 1970-01-01T00:00:00Z: one from 1970 to the end of 9999.
#[logic(open)]
pub fn is_http_date_nanos(nanos: Int) -> bool {
    pearlite! { 0 <= nanos && nanos < 253_402_300_800_000_000_000 }
}

extern_spec! {
    mod httpdate {
        #[requires(is_http_date_nanos(system_time_nanos(time)))]
        fn fmt_http_date(time: SystemTime) -> String;

        #[ensures(match result {
            Ok(time) => is_http_date_nanos(system_time_nanos(time)),
            Err(_) => true,
        })]
        fn parse_http_date(text: &str) -> Result<SystemTime, Error>;
    }
}
