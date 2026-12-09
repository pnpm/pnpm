//! Creusot contracts for functions that `creusot-std` leaves unspecified,
//! for pnpm's verified crates to call: some of the standard library's, and
//! those of third-party crates.
//!
//! Creusot trusts a contract here: it assumes the postcondition and proves
//! nothing about the body. These stand in for that proof:
//!
//! - `tests.rs` and its submodules run the real function behind a contract
//!   on generated inputs that meet the precondition, and check the
//!   postcondition. A contract that claims more than the function does
//!   fails a test, and one that no result satisfies cannot pass. A
//!   precondition that admits an input the function panics on fails a test
//!   as well. A module whose contracts no test runs says so, and says what
//!   its contracts rest on, to check again on a change or an upgrade.
//! - `theorems.rs` holds verified callers, so a contract too weak to be
//!   used fails to prove.
//!
//! A logic axiom such as `str_model::str_size_bound` describes no function,
//! so neither check applies to it, and its documentation gives its source.
//! A module of logic definitions such as `calendar` states nothing to check.
//! The checks of the contracts that use its definitions test them.
//!
//! Everything but the tests is compiled only by `cargo creusot`. A verified
//! crate depends on this one under `[target.'cfg(creusot)'.dependencies]`
//! and loads it with `use pnpm_creusot_models as _;`. See
//! `pnpm/VERIFICATION.md`.

#![cfg_attr(creusot, feature(pattern))]

#[cfg(creusot)]
pub mod calendar;
#[cfg(creusot)]
pub mod httpdate_model;
#[cfg(creusot)]
pub mod jiff_model;
#[cfg(creusot)]
pub mod node_semver_model;
#[cfg(creusot)]
pub mod ssri_model;
#[cfg(creusot)]
pub mod str_model;
#[cfg(creusot)]
pub mod system_time_model;
#[cfg(creusot)]
pub mod tlog_tiles_model;
#[cfg(creusot)]
pub mod utf8;

#[cfg(creusot)]
mod byte_model;
#[cfg(creusot)]
mod first_char_model;
#[cfg(creusot)]
mod int_model;
#[cfg(creusot)]
mod num_cpus_model;
#[cfg(creusot)]
mod pipe_model;
#[cfg(creusot)]
mod result_model;
#[cfg(creusot)]
mod slice_model;

#[cfg(test)]
mod tests;
#[cfg(creusot)]
#[expect(dead_code, reason = "a theorem is proved, never called")]
mod theorems;
