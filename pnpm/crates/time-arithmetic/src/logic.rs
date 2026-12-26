//! The logic functions the contracts are stated in.

use crate::ReleaseCutoff;
use creusot_std::{
    logic::Int,
    macros::logic,
};
use pnpm_creusot_models::jiff_model::timestamp_nanos;

/// The nanoseconds in `minutes` minutes.
#[logic(open)]
pub fn age_nanos(minutes: Int) -> Int {
    pearlite! { minutes * 60_000_000_000 }
}

/// Whether `cutoff` admits a version published `published_nanos`
/// nanoseconds after 1970-01-01T00:00:00Z.
#[logic(open)]
pub fn admits_nanos(cutoff: ReleaseCutoff, published_nanos: Int) -> bool {
    pearlite! {
        match cutoff {
            ReleaseCutoff::At(at) => published_nanos <= timestamp_nanos(at),
            ReleaseCutoff::BeforeEarliest => false,
        }
    }
}
