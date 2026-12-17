//! Python distributions whose commands are a project's tools: a
//! `pypi:<name>@<specifiers>` entry of `devDependencies`.
//!
//! Resolving a distribution and installing its environment runs a Python
//! interpreter, which a crate above the resolver chain and the deps
//! restorer owns. It registers a [`PypiToolBuilder`] with [`set_builder`]
//! before an install, and the resolver and the fetcher reach it through
//! [`builder`].
//!
//! The directory a build returns has the layout of a built crate tool:
//! [`MANIFEST_FILE`] names the commands in [`BIN_DIR`].

#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

pub use pnpm_crate_tool::{
    BIN_DIR,
    BuilderFuture,
    MANIFEST_FILE,
};
pub use pnpm_lockfile::{
    PypiPackage,
    PypiResolution,
    PypiWheel,
};
pub use resolver::PypiToolResolver;

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        RwLock,
    },
};

mod resolver;

/// The release of a distribution that specifiers select, with everything
/// its environment holds.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPypiTool {
    pub version: String,
    pub resolution: PypiResolution,
}

/// A distribution the lockfile records as a tool.
#[derive(Debug, Clone, Copy)]
pub struct LockedPypiTool<'a> {
    /// The normalized name of the distribution.
    pub name: &'a str,
    pub version: &'a str,
    pub resolution: &'a PypiResolution,
}

/// Resolves Python distributions and installs their environments for an
/// install.
pub trait PypiToolBuilder: Send + Sync {
    /// The newest release of the distribution `name` that `specifiers`
    /// accept, as [`pnpm_tool_protocol::pypi_version_specifiers`] reads
    /// them. Empty `specifiers` accept the newest stable release.
    fn resolve<'a>(
        &'a self,
        name: &'a str,
        specifiers: &'a str,
    ) -> BuilderFuture<'a, ResolvedPypiTool>;

    /// The directory that holds the commands of `tool` and a
    /// [`MANIFEST_FILE`] that names them. Installs the environment of the
    /// tool unless an earlier install already did.
    fn build<'a>(&'a self, tool: LockedPypiTool<'a>) -> BuilderFuture<'a, PathBuf>;

    /// What an environment depends on besides the tool's resolution, such
    /// as the machine. Environments of a resolution with other inputs are
    /// other environments.
    fn build_inputs(&self) -> String;
}

static BUILDER: RwLock<Option<Arc<dyn PypiToolBuilder>>> = RwLock::new(None);

/// Make `builder` the one the following installs use.
pub fn set_builder(builder: Arc<dyn PypiToolBuilder>) {
    *BUILDER.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(builder);
}

/// The builder [`set_builder`] registered.
pub fn builder() -> Result<Arc<dyn PypiToolBuilder>, PypiToolsUnavailableError> {
    BUILDER
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .ok_or(PypiToolsUnavailableError)
}

/// No [`PypiToolBuilder`] is registered, as when the install does not run
/// from the `pnpm` command.
#[derive(Debug, Display, Error, Diagnostic)]
#[display("This install cannot install Python tools")]
#[diagnostic(code(ERR_PNPM_PYPI_TOOLS_UNAVAILABLE))]
pub struct PypiToolsUnavailableError;
