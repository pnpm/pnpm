//! Waiting for the process group of a signalled child to drain.
//!
//! The wait has no deadline, and this module has no clock to build one
//! from. Whoever sent the signal owns the grace, as
//! [`PROCESS_LIFETIME.md`](../../PROCESS_LIFETIME.md#shutdown-deadlines)
//! says.

use std::time::Duration;

const FIRST_PAUSE: Duration = Duration::from_millis(20);

/// Each check on Linux reads the process table, and a shutdown may take
/// minutes, so the pauses between checks double up to this.
const LONGEST_PAUSE: Duration = Duration::from_millis(500);

/// Call `pause` between checks of `is_running` until it reports `false`.
pub(super) fn wait_until_drained(
    mut is_running: impl FnMut() -> bool,
    mut pause: impl FnMut(Duration),
) {
    let mut interval = FIRST_PAUSE;
    while is_running() {
        pause(interval);
        interval = interval.saturating_mul(2).min(LONGEST_PAUSE);
    }
}

#[cfg(test)]
mod tests;
