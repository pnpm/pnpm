//! pnpz installs system packages from a Nix binary cache into `/nix/store`,
//! without Nix. See `pnpz/README.md` for what this proof of concept covers.
#![cfg(unix)]

pub mod archive;
pub mod binary_cache;
pub mod catalog;
pub mod closure;
pub mod environment;
pub mod image;
pub mod install;
pub mod lockfile;
pub mod manifest;
pub mod project;
pub mod remotes;
#[cfg(target_os = "linux")]
pub mod sandbox;
pub mod store;
pub mod system;
pub mod template;

pub use cli::run;
pub use pnpm_network::ThrottledClient;
pub use pnpz_nix_store::{
    NarHash,
    NarInfo,
    ParseNarInfoError,
    ParseStorePathError,
    SignatureError,
    StorePath,
    TrustedKey,
    nar::UnpackError,
};

mod body;
mod cli;
mod commands;
mod version;
