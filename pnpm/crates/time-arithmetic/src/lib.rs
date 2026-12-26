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
//! - [`release_cutoff`] returns `now` less the age, and
//!   [`ReleaseCutoff::BeforeEarliest`] exactly when that instant precedes the
//!   earliest timestamp jiff represents.
//! - [`ReleaseCutoff::admits`] admits a publication time exactly when it is
//!   at or before the cutoff, so a greater age admits no version that a
//!   lesser one rejects.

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
use logic::{
    admits_nanos,
    age_nanos,
};
#[cfg(creusot)]
use pnpm_creusot_models::jiff_model::{
    duration_nanos,
    min_timestamp_nanos,
    timestamp_nanos,
    timestamp_range,
};

/// The cutoff a `minimumReleaseAge` puts on publication times.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(creusot), derive(PartialEq, Eq))]
pub enum ReleaseCutoff {
    /// A version published at or before this instant is old enough.
    At(Timestamp),
    /// The age reaches back before [`Timestamp::MIN`], so no version is old
    /// enough.
    BeforeEarliest,
}

impl ReleaseCutoff {
    /// Whether a version published at `published_at` is old enough.
    #[cfg_attr(creusot, ensures(result == admits_nanos(self, timestamp_nanos(published_at))))]
    #[must_use]
    pub fn admits(self, published_at: Timestamp) -> bool {
        match self {
            Self::At(cutoff) => published_at.as_nanosecond() <= cutoff.as_nanosecond(),
            Self::BeforeEarliest => false,
        }
    }

    /// The cutoff as the latest admitted publication time, with
    /// [`Self::BeforeEarliest`] saturated to [`Timestamp::MIN`]. A caller
    /// that holds the cutoff as a timestamp then also admits a version
    /// published at [`Timestamp::MIN`] itself.
    // Creusot cannot translate `Timestamp::MIN`, a constant of another crate.
    #[cfg(not(creusot))]
    #[must_use]
    pub fn saturating_timestamp(self) -> Timestamp {
        match self {
            Self::At(cutoff) => cutoff,
            Self::BeforeEarliest => Timestamp::MIN,
        }
    }
}

/// Milliseconds since the Unix epoch, rounded down.
#[cfg_attr(creusot, ensures(result@ == timestamp_nanos(timestamp).div_euclid(1_000_000)))]
#[must_use]
#[expect(
    clippy::missing_panics_doc,
    reason = "a `Timestamp` spans the years -9999 to 9999, whose milliseconds fit in `i64`"
)]
pub fn unix_millis(timestamp: Timestamp) -> i64 {
    #[cfg(creusot)]
    proof_assert! { timestamp_range(timestamp); true };
    i64::try_from(timestamp.as_nanosecond().div_euclid(1_000_000))
        .expect("timestamp milliseconds fit in i64")
}

/// A release age of `minutes` as a duration.
#[cfg_attr(creusot, ensures(match result {
    None => minutes@ * 60_000 < i64::MIN@ || i64::MAX@ < minutes@ * 60_000,
    Some(duration) => i64::MIN@ <= minutes@ * 60_000 && minutes@ * 60_000 <= i64::MAX@
        && duration_nanos(duration) == age_nanos(minutes@),
}))]
#[must_use]
pub fn duration_minutes(minutes: i64) -> Option<SignedDuration> {
    minutes.checked_mul(60_000).map(SignedDuration::from_millis)
}

/// The cutoff that a `minimumReleaseAge` of `minutes` puts on publication
/// times at `now`.
#[cfg_attr(creusot, ensures(match result {
    ReleaseCutoff::At(cutoff) => min_timestamp_nanos() <= timestamp_nanos(now) - age_nanos(minutes@)
        && timestamp_nanos(cutoff) == timestamp_nanos(now) - age_nanos(minutes@),
    ReleaseCutoff::BeforeEarliest => timestamp_nanos(now) - age_nanos(minutes@) < min_timestamp_nanos(),
}))]
#[must_use]
pub fn release_cutoff(now: Timestamp, minutes: u64) -> ReleaseCutoff {
    #[cfg(creusot)]
    proof_assert! { timestamp_range(now); true };
    let Ok(minutes) = i64::try_from(minutes) else {
        return ReleaseCutoff::BeforeEarliest;
    };
    let Some(age) = duration_minutes(minutes) else {
        return ReleaseCutoff::BeforeEarliest;
    };
    match now.checked_sub(age) {
        Ok(cutoff) => ReleaseCutoff::At(cutoff),
        Err(_) => ReleaseCutoff::BeforeEarliest,
    }
}

#[cfg(test)]
mod tests;
#[cfg(creusot)]
#[expect(dead_code, reason = "a theorem is proved, never called")]
mod theorems;
