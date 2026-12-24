//! Options of mimalloc, the allocator the binary installs on this target.

use pnpm_ffi_process::{
    OtherThreads,
    SingleThreaded,
};
use std::ffi::c_long;

/// mimalloc holds freed memory for a second by default, which on a machine
/// with little memory adds up over an install. Purging without a delay slows
/// commands that finish within milliseconds.
const PURGE_DELAY_MILLISECONDS: c_long = 100;

pub(crate) fn shorten_purge_delay(single_threaded: &SingleThreaded) -> Result<(), OtherThreads> {
    pnpm_ffi_mimalloc::set_default_purge_delay(single_threaded, PURGE_DELAY_MILLISECONDS)
}

pub(crate) fn trace_purge_delay() {
    tracing::debug!(
        target: "pnpm::allocator",
        purge_delay = pnpm_ffi_mimalloc::purge_delay(),
        "mimalloc options",
    );
}
