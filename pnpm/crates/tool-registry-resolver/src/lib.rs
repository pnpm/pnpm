//! Resolves `<alias>@aqua:<name>@<selector>` dependencies, where `<name>` is
//! a tool of the [aqua registry](https://github.com/aquaproj/aqua-registry):
//! a command-line tool installed from the archive its publisher releases.

#[cfg(target_family = "wasm")]
extern crate pnpm_http as reqwest;

pub use error::ToolResolverError;
pub use pnpm_github_releases::GitHubAuth;
pub use pnpm_lockfile::PlatformSelector;
pub use resolver::{
    RESOLVED_VIA,
    ToolRegistryResolver,
};

mod asset;
mod entry;
mod error;
mod expression;
mod go_version;
mod platform;
mod release;
mod resolver;
mod select;
mod spec;
mod template;
mod variants;
