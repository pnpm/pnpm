//! Crates whose executables are a project's tools: a `crate:<name>@<requirement>`
//! entry of `devDependencies`.
//!
//! Resolving and building a crate runs Cargo and reads the Cargo index, which
//! the command-line crate owns. It registers a [`CrateToolBuilder`] with
//! [`set_builder`] before an install, and the resolver and the fetcher reach
//! it through [`builder`].

#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

pub use pnpm_lockfile::CrateResolution;
pub use resolver::CrateToolResolver;

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        Arc,
        RwLock,
    },
};

mod resolver;

/// The future a [`CrateToolBuilder`] returns.
pub type BuilderFuture<'a, Output> =
    Pin<Box<dyn Future<Output = miette::Result<Output>> + Send + 'a>>;

/// The release of a crate that a requirement selects.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedCrateTool {
    pub version: String,
    pub resolution: CrateResolution,
}

/// A crate the lockfile records as a tool.
#[derive(Debug, Clone, Copy)]
pub struct LockedCrateTool<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub resolution: &'a CrateResolution,
}

/// The file in a built tool's directory that names its executables in `bin`,
/// as a `package.json` does.
pub const MANIFEST_FILE: &str = "package.json";

/// The directory of a built tool's directory that holds its executables.
pub const BIN_DIR: &str = "bin";

/// The path of the executable `name` in a built tool's directory.
#[must_use]
pub fn executable_path(name: &str) -> String {
    format!("{BIN_DIR}/{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Resolves and builds crates for an install.
pub trait CrateToolBuilder: Send + Sync {
    /// The newest release of the crate `name` that `requirement` accepts.
    /// An empty `requirement` accepts the newest stable release.
    fn resolve<'a>(
        &'a self,
        name: &'a str,
        requirement: &'a str,
    ) -> BuilderFuture<'a, ResolvedCrateTool>;

    /// For each of `requirements`, the newest release of the crate `name` it
    /// accepts, read from the Cargo index without downloading the crate's
    /// archive. An empty requirement accepts the newest stable release.
    fn latest_versions<'a>(
        &'a self,
        name: &'a str,
        requirements: &'a [&'a str],
    ) -> BuilderFuture<'a, Vec<Option<String>>>;

    /// The directory that holds the built executables of `tool` and a
    /// [`MANIFEST_FILE`] that names them. Builds the crate unless an earlier
    /// install already did.
    fn build<'a>(&'a self, tool: LockedCrateTool<'a>) -> BuilderFuture<'a, PathBuf>;

    /// What a build depends on besides the crate's release, such as the
    /// machine and the Cargo configuration. Builds of a release with other
    /// inputs are other builds.
    fn build_inputs(&self) -> String;
}

static BUILDER: RwLock<Option<Arc<dyn CrateToolBuilder>>> = RwLock::new(None);

/// Make `builder` the one the following installs use.
pub fn set_builder(builder: Arc<dyn CrateToolBuilder>) {
    *BUILDER.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(builder);
}

/// The builder [`set_builder`] registered.
pub fn builder() -> Result<Arc<dyn CrateToolBuilder>, CrateToolsUnavailableError> {
    BUILDER
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .ok_or(CrateToolsUnavailableError)
}

/// The store is read-only and holds no build of a crate tool.
#[derive(Debug, Display, Error, Diagnostic, Clone)]
#[display(
    "Cannot build crate {name} {version} because the store is read-only (frozenStore is enabled)"
)]
#[diagnostic(
    code(ERR_PNPM_FROZEN_STORE_NEEDS_BUILD),
    help("Seed the store with the build of this crate, or turn off frozenStore.")
)]
pub struct FrozenStoreNeedsBuildError {
    pub name: String,
    pub version: String,
}

/// No [`CrateToolBuilder`] is registered, as when the install does not run
/// from the `pnpm` command.
#[derive(Debug, Display, Error, Diagnostic)]
#[display("This install cannot build crates")]
#[diagnostic(code(ERR_PNPM_CRATE_TOOLS_UNAVAILABLE))]
pub struct CrateToolsUnavailableError;
