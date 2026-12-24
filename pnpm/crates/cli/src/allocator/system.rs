//! The system allocator has no options pnpm sets.

use pnpm_ffi_process::{
    OtherThreads,
    SingleThreaded,
};

#[expect(clippy::unnecessary_wraps, reason = "the mimalloc twin refuses while threads run")]
pub(crate) fn shorten_purge_delay(_: &SingleThreaded) -> Result<(), OtherThreads> {
    Ok(())
}

pub(crate) fn trace_purge_delay() {}
