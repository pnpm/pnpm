//! Properties stated for every input, each as a verified caller.

use crate::release_cutoff;
use creusot_std::macros::{
    ensures,
    requires,
};
use jiff::Timestamp;
use pnpm_creusot_models::jiff_model::timestamp_nanos;

/// A greater `minimumReleaseAge` gives a cutoff no later than a lesser one
/// does, and no cutoff where the lesser one gives none. So it admits no
/// version that the lesser age rejects.
#[requires(lesser@ <= greater@)]
#[ensures(result)]
pub fn greater_age_cuts_off_no_later(now: Timestamp, lesser: u64, greater: u64) -> bool {
    match (release_cutoff(now, lesser), release_cutoff(now, greater)) {
        (Some(lesser_cutoff), Some(greater_cutoff)) => {
            greater_cutoff.as_nanosecond() <= lesser_cutoff.as_nanosecond()
        }
        (Some(_), None) => true,
        (None, greater_cutoff) => greater_cutoff.is_none(),
    }
}

/// A later `now` gives a cutoff no earlier than an earlier `now` does, and a
/// cutoff wherever the earlier `now` gives one. So a version that an age
/// admits stays admitted as time goes on.
#[requires(timestamp_nanos(earlier) <= timestamp_nanos(later))]
#[ensures(result)]
pub fn later_now_cuts_off_no_earlier(earlier: Timestamp, later: Timestamp, minutes: u64) -> bool {
    match (release_cutoff(earlier, minutes), release_cutoff(later, minutes)) {
        (Some(earlier_cutoff), Some(later_cutoff)) => {
            earlier_cutoff.as_nanosecond() <= later_cutoff.as_nanosecond()
        }
        (Some(_), None) => false,
        (None, _) => true,
    }
}
