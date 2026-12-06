//! Creusot contracts for functions that `creusot-std` leaves unspecified,
//! for pnpm's verified crates to call: some of the standard library's, and
//! those of third-party crates.
//!
//! Creusot trusts a contract here: it assumes the postcondition and proves
//! nothing about the body. These stand in for that proof:
//!
//! - The tests in `tests.rs` and its submodules run each real function on
//!   generated inputs and check the postcondition, so a contract that claims
//!   more than the function does fails a test, and one that no result
//!   satisfies cannot pass.
//! - `theorems.rs` holds verified callers, so a contract too weak to be
//!   used fails to prove.
//!
//! A logic axiom such as `str_model::str_size_bound` describes no function,
//! so neither check applies to it, and its documentation gives its source.
//! An axiom about every value of a type, such as
//! `jiff_model::timestamp_range`, has a test that checks it through the
//! functions that read those values.
//!
//! Everything but the tests is compiled only by `cargo creusot`. A verified
//! crate depends on this one under `[target.'cfg(creusot)'.dependencies]`
//! and loads it with `use pnpm_creusot_models as _;`. See
//! `pnpm/VERIFICATION.md`.

#![cfg_attr(creusot, feature(pattern))]

#[cfg(creusot)]
pub mod jiff_model;
#[cfg(creusot)]
pub mod node_semver_model;
#[cfg(creusot)]
pub mod str_model;
#[cfg(creusot)]
pub mod utf8;

#[cfg(creusot)]
mod first_char_model;
#[cfg(creusot)]
mod int_model;
#[cfg(creusot)]
mod num_cpus_model;
#[cfg(creusot)]
mod pipe_model;
#[cfg(creusot)]
mod slice_model;

#[cfg(test)]
mod tests;
#[cfg(creusot)]
#[expect(dead_code, reason = "a theorem is proved, never called")]
mod theorems;
