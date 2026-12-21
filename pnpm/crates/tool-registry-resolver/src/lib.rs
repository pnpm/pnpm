//! Resolves the command-line tools pnpm installs from the archives their
//! publishers release:
//!
//! - `<alias>@aqua:<name>@<selector>`, where `<name>` is a tool of the
//!   [aqua registry](https://github.com/aquaproj/aqua-registry);
//! - `<alias>@gh-release:<owner>/<repo>@<selector>`, a tool whose downloads
//!   are found among the assets of the repository's GitHub releases.

#[cfg(target_family = "wasm")]
extern crate pnpm_http as reqwest;

pub use error::ToolResolverError;
pub use pnpm_github_releases::{
    GitHubAuth,
    GithubMirror,
};
pub use pnpm_lockfile::PlatformSelector;
pub use pnpm_resolving_resolver_base::ReleaseToolEntry;
pub use resolver::{
    RESOLVED_VIA,
    ToolRegistryResolver,
};
pub use select::MissingReleaseTime;

mod asset;
mod entry;
mod error;
mod expression;
mod go_version;
mod platform;
mod release;
mod release_assets;
mod resolver;
mod select;
mod spec;
mod template;
mod variants;
