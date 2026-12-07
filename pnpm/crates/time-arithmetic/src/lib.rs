//! Arithmetic on jiff timestamps and durations: Unix milliseconds, and the
//! cutoff that `minimumReleaseAge` puts on publication times.
//!
//! Creusot proves, see `pnpm/VERIFICATION.md`, that no function here panics,
//! and that:
//!
//! - [`unix_millis`] rounds the timestamp's nanoseconds down to milliseconds,
//!   which always fit in an `i64`.
//! - [`duration_minutes`] returns `None` exactly when the minutes overflow an
//!   `i64` as milliseconds.
//! - [`release_cutoff`] returns `now` less the age, and `None` exactly when
//!   that instant precedes the earliest timestamp jiff represents.
//!
//! A `minimumReleaseAge` admits a version when its publication time is no
//! later than the cutoff. The theorems state, for every `now` and age, that a
//! greater age gives a cutoff no later than a lesser age does, and that a
//! later `now` gives a cutoff no earlier than an earlier `now` does. So raising
//! `minimumReleaseAge` admits no version that the lesser age rejects, and a
//! version that an age admits stays admitted as time goes on.

#[cfg(creusot)]
pub mod logic;

#[cfg(creusot)]
use creusot_std::macros::{
    ensures,
    proof_assert,
};
use jiff::{
    SignedDuration,
    Timestamp,
};
#[cfg(creusot)]
use logic::age_nanos;
#[cfg(creusot)]
use pnpm_creusot_models::jiff_model::{
    duration_nanos,
    min_timestamp_nanos,
    timestamp_nanos,
    timestamp_range,
};

/// Milliseconds since the Unix epoch, rounding down for dates before it.
#[cfg_attr(creusot, ensures(result@ == timestamp_nanos(timestamp).div_euclid(1_000_000)))]
#[must_use]
pub fn unix_millis(timestamp: Timestamp) -> i64 {
    #[cfg(creusot)]
    proof_assert! { timestamp_range(timestamp); true };
    i64::try_from(timestamp.as_nanosecond().div_euclid(1_000_000))
        .expect("timestamp milliseconds fit in i64")
}

/// Convert a release age in minutes without overflowing its duration.
#[cfg_attr(creusot, ensures(match result {
    None => minutes@ * 60_000 < i64::MIN@ || i64::MAX@ < minutes@ * 60_000,
    Some(duration) => i64::MIN@ <= minutes@ * 60_000 && minutes@ * 60_000 <= i64::MAX@
        && duration_nanos(duration) == age_nanos(minutes@),
}))]
#[must_use]
pub fn duration_minutes(minutes: i64) -> Option<SignedDuration> {
    minutes.checked_mul(60_000).map(SignedDuration::from_millis)
}

/// The latest publication time that a `minimumReleaseAge` of `minutes`
/// admits at `now`: `now` less the age. `None` when that instant precedes the
/// earliest timestamp jiff represents, which a large enough age reaches.
#[cfg_attr(creusot, ensures(match result {
    Some(cutoff) => min_timestamp_nanos() <= timestamp_nanos(now) - age_nanos(minutes@)
        && timestamp_nanos(cutoff) == timestamp_nanos(now) - age_nanos(minutes@),
    None => timestamp_nanos(now) - age_nanos(minutes@) < min_timestamp_nanos(),
}))]
#[must_use]
pub fn release_cutoff(now: Timestamp, minutes: u64) -> Option<Timestamp> {
    #[cfg(creusot)]
    proof_assert! { timestamp_range(now); true };
    let minutes = i64::try_from(minutes).ok()?;
    let age = duration_minutes(minutes)?;
    now.checked_sub(age).ok()
}

#[cfg(test)]
mod tests;
#[cfg(creusot)]
#[expect(dead_code, reason = "a theorem is proved, never called")]
mod theorems;
