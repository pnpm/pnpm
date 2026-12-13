//! Holds the workspace to the `unsafe` policy in `UNSAFE_POLICY.md`.
//!
//! The policy's rule is that a crate either abstracts a foreign or
//! raw-pointer API or holds no `unsafe` at all. The workspace manifest
//! lints `unsafe_code` for every member; [`exempt`] records which crates
//! may opt out of it, and [`audit`] fails the rest.
//!
//! The record lives in code rather than in the policy document so the two
//! cannot drift: a crate added to one tier without an entry here is caught
//! by [`audit`], and an entry whose crate no longer holds any `unsafe` is
//! caught as stale.

pub use crates::{
    Member,
    members,
};
pub use exemption::{
    Exemption,
    Tier,
    exempt,
};
pub use scan::{
    Finding,
    Occurrence,
    audit,
};

mod crates;
mod exemption;
mod scan;

/// The repository root, found by walking up from this crate's directory.
///
/// `CARGO_MANIFEST_DIR` is where this crate is, and the root is where the
/// workspace manifest is, so the walk stops at the first directory whose
/// `Cargo.toml` holds a `workspace` table.
///
/// # Panics
///
/// Panics if no ancestor of this crate's directory declares a workspace.
#[must_use]
pub fn workspace_root() -> std::path::PathBuf {
    let mut directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    loop {
        if crates::declares_a_workspace(&directory.join("Cargo.toml")) {
            return directory.to_path_buf();
        }
        directory = directory.parent().expect("this crate sits under the workspace root");
    }
}
