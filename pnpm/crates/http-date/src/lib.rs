//! Conversions to an HTTP date, the form of the time that `If-Modified-Since`
//! carries (RFC 9110 §5.6.7).
//!
//! `httpdate` formats a time from 1970 to the end of 9999 and panics on any
//! other. Creusot proves, see `pnpm/VERIFICATION.md`, that no function here
//! panics, and that [`http_date`] returns `None` exactly for a time before
//! 1970.

#[cfg(creusot)]
use creusot_std::macros::{
    ensures,
    proof_assert,
};
use jiff::Timestamp;
#[cfg(creusot)]
use pnpm_creusot_models::jiff_model::{
    timestamp_nanos,
    timestamp_range,
};
use std::time::SystemTime;

/// `timestamp` as an HTTP date. `None` before 1970-01-01T00:00:00Z.
#[cfg_attr(creusot, ensures(match result {
    None => timestamp_nanos(timestamp) < 0,
    Some(_) => 0 <= timestamp_nanos(timestamp),
}))]
#[must_use]
pub fn http_date(timestamp: Timestamp) -> Option<String> {
    #[cfg(creusot)]
    proof_assert! { timestamp_range(timestamp); true };
    if timestamp.as_nanosecond() < 0 {
        return None;
    }
    SystemTime::try_from(timestamp).ok().map(httpdate::fmt_http_date)
}

/// `text` as [`http_date`] writes it, when `text` is an HTTP date in any of
/// the forms RFC 9110 accepts. `None` when it is not one, or when it names a
/// time before 1970.
#[must_use]
pub fn normalize_http_date(text: &str) -> Option<String> {
    httpdate::parse_http_date(text).ok().map(httpdate::fmt_http_date)
}

#[cfg(test)]
mod tests;
