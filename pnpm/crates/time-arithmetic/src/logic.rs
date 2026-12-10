//! The logic functions the contracts are stated in.

use creusot_std::{
    logic::Int,
    macros::logic,
};

/// The nanoseconds in `minutes` minutes.
#[logic(open)]
pub fn age_nanos(minutes: Int) -> Int {
    pearlite! { minutes * 60_000_000_000 }
}
