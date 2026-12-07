//! [`SystemTime`] stated as a number: the nanoseconds since
//! 1970-01-01T00:00:00Z.
//!
//! The orphan rule forbids a `View` impl for [`SystemTime`] in this crate, so
//! the contracts relate it through [`system_time_nanos`] instead.

use creusot_std::{
    logic::Int,
    macros::logic,
};
use std::time::SystemTime;

/// The nanoseconds from 1970-01-01T00:00:00Z to `time`, negative before it.
#[logic(opaque)]
#[expect(unused_variables, reason = "an opaque logic function has no body")]
pub fn system_time_nanos(time: SystemTime) -> Int {
    dead
}
