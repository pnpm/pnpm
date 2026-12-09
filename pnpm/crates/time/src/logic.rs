//! What the contracts read from a string: whether
//! `pnpm_iso_timestamp::unix_millis` reads it, and the time it reads.

use creusot_std::{
    logic::{
        Int,
        Seq,
    },
    macros::logic,
};

/// Whether `pnpm_iso_timestamp::unix_millis` reads `input`, which spells a
/// time as `YYYY-MM-DDTHH:MM:SS.sssZ`.
#[logic(open)]
pub fn is_iso_timestamp(input: Seq<char>) -> bool {
    pearlite! { pnpm_iso_timestamp::logic::is_timestamp(input.to_bytes()) }
}

/// The milliseconds from 1970-01-01T00:00:00.000Z to the time `input`
/// spells, when [`is_iso_timestamp`] holds of it.
#[logic(open)]
pub fn iso_timestamp_millis(input: Seq<char>) -> Int {
    pearlite! { pnpm_iso_timestamp::logic::unix_millis(input.to_bytes()) }
}
