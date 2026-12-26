//! Properties stated for every input, each as a verified caller.

use crate::release_cutoff;
use creusot_std::macros::{
    ensures,
    requires,
};
use jiff::Timestamp;
use pnpm_creusot_models::jiff_model::timestamp_nanos;

/// A greater `minimumReleaseAge` admits no version that a lesser one rejects.
#[requires(lesser@ <= greater@)]
#[ensures(result)]
pub fn greater_age_admits_no_more(
    now: Timestamp,
    lesser: u64,
    greater: u64,
    published_at: Timestamp,
) -> bool {
    !release_cutoff(now, greater).admits(published_at)
        || release_cutoff(now, lesser).admits(published_at)
}

/// A version that a `minimumReleaseAge` admits stays admitted as time goes on.
#[requires(timestamp_nanos(earlier) <= timestamp_nanos(later))]
#[ensures(result)]
pub fn later_now_admits_no_less(
    earlier: Timestamp,
    later: Timestamp,
    minutes: u64,
    published_at: Timestamp,
) -> bool {
    !release_cutoff(earlier, minutes).admits(published_at)
        || release_cutoff(later, minutes).admits(published_at)
}
