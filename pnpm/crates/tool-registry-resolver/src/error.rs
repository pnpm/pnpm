//! Why a registry tool could not be resolved.

use std::sync::Arc;

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;

use crate::{
    asset::AssetError,
    entry::EntryError,
    expression::ExpressionError,
    release::ReleaseError,
};

#[derive(Debug, Display, Error, Diagnostic)]
pub enum ToolResolverError {
    #[display("No release of {name} matches {selector}")]
    #[diagnostic(code(ERR_PNPM_TOOL_NO_MATCHING_VERSION))]
    NoMatchingVersion { name: String, selector: String },

    #[display(
        "{name} {version} matches {selector} but was released too recently for minimumReleaseAge, and no older release matches"
    )]
    #[diagnostic(
        code(ERR_PNPM_TOOL_NO_MATURE_MATCHING_VERSION),
        help("Wait for the release to age, or list the tool in minimumReleaseAgeExclude.")
    )]
    NoMatureMatchingVersion { name: String, version: String, selector: String },

    #[display("{name} {version} cannot be installed: {reason}")]
    #[diagnostic(code(ERR_PNPM_TOOL_NOT_INSTALLABLE))]
    NotInstallable {
        name: String,
        version: String,
        #[error(source)]
        reason: AssetError,
    },

    #[display("The release of {name} {version} has no download pnpm can verify for any platform")]
    #[diagnostic(
        code(ERR_PNPM_TOOL_NO_DOWNLOADS),
        help(
            "The release may lack the files the tool registry names, or publish them without a checksum for this platform."
        )
    )]
    NoDownloads { name: String, version: String },

    #[display("The tool registry's entry of {name} cannot be read: {reason}")]
    #[diagnostic(code(ERR_PNPM_TOOL_REGISTRY_ENTRY))]
    Entry {
        name: String,
        #[error(source)]
        reason: EntryError,
    },

    #[display("The tool registry's version filter of {name} cannot be read: {reason}")]
    #[diagnostic(code(ERR_PNPM_TOOL_REGISTRY_ENTRY))]
    Filter {
        name: String,
        #[error(source)]
        reason: ExpressionError,
    },

    #[display(
        "{name} has no repository to list versions from, so its version has to be given exactly"
    )]
    #[diagnostic(code(ERR_PNPM_TOOL_VERSION_REQUIRED))]
    VersionRequired {
        #[error(not(source))]
        name: String,
    },

    #[display("Failed to download {url} to compute its checksum: {error}")]
    #[diagnostic(code(ERR_PNPM_TOOL_DOWNLOAD))]
    Download {
        url: String,
        #[error(source)]
        error: Arc<reqwest::Error>,
    },

    #[diagnostic(transparent)]
    Release(#[error(source)] ReleaseError),
}
