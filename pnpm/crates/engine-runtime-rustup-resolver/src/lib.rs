//! Resolves `rustup@tool:<spec>` (alias `rustup@runtime:<spec>`) dependencies
//! from the Rust distribution server (or `tools.rust.mirror`).

#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

#[cfg(target_family = "wasm")]
extern crate pnpm_http as reqwest;

pub use read_rustup_assets::ReadRustupAssetsError;
pub use rustup_resolver::{
    RustupResolver,
    RustupResolverError,
};

mod read_rustup_assets;
mod rustup_resolver;
