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
    release::ReleaseError,
    release_assets::ReleaseAssetError,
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
        help("Wait for the release to age, or select an older version.")
    )]
    NoMatureMatchingVersion { name: String, version: String, selector: String },

    #[display(
        "{name} {version} matches {selector} but has no publication time for minimumReleaseAge"
    )]
    #[diagnostic(
        code(ERR_PNPM_MISSING_TIME),
        help(
            "Set minimumReleaseAgeIgnoreMissingTime to true to allow undated tool versions, or set minimumReleaseAge to 0."
        )
    )]
    MissingReleaseTime { name: String, version: String, selector: String },

    #[display("{name} {version} has no download for required platform {target}")]
    #[diagnostic(code(ERR_PNPM_TOOL_REQUIRED_PLATFORM))]
    MissingRequiredTarget { name: String, version: String, target: String },

    #[display("The aqua registry has no release that pnpm may read")]
    #[diagnostic(
        code(ERR_PNPM_TOOL_NO_REGISTRY_REVISION),
        help(
            "A release of the aqua registry waits for minimumReleaseAge, as a new version of a package does."
        )
    )]
    NoRegistryRevision,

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
            "The release may have no file for the platforms pnpm locks, or publish them without a checksum. supportedArchitectures.resolve sets the platforms."
        )
    )]
    NoDownloads { name: String, version: String },

    #[display("The aqua registry's entry of {name} cannot be read: {reason}")]
    #[diagnostic(code(ERR_PNPM_TOOL_REGISTRY_ENTRY))]
    Entry {
        name: String,
        #[error(source)]
        reason: EntryError,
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

    #[display(
        "The release of {name} {version} has no asset built for a platform pnpm installs tools on"
    )]
    #[diagnostic(
        code(ERR_PNPM_TOOL_NO_MATCHING_ASSETS),
        help(
            "pnpm installs an asset whose name says its system (linux, darwin or macos, windows) and its architecture (x86_64 or amd64, aarch64 or arm64). The ghReleaseTools setting can name an asset that does not."
        )
    )]
    NoMatchingAssets { name: String, version: String },

    #[display("The assets of {name} {version} cannot be installed: {reason}")]
    #[diagnostic(
        code(ERR_PNPM_TOOL_RELEASE_ASSETS),
        help("The ghReleaseTools setting can name the asset and the commands of {name}.")
    )]
    ReleaseAssets {
        name: String,
        version: String,
        #[error(source)]
        reason: ReleaseAssetError,
    },

    #[display("{url} does not match the checksum GitHub reports for it")]
    #[diagnostic(code(ERR_PNPM_TOOL_CHECKSUM_MISMATCH))]
    ChecksumMismatch {
        #[error(not(source))]
        url: String,
    },

    #[display("{url} is larger than the {max_bytes} bytes pnpm reads to find the tool's program")]
    #[diagnostic(code(ERR_PNPM_TOOL_ARCHIVE_TOO_LARGE))]
    ArchiveTooLarge { url: String, max_bytes: usize },

    #[display("Failed to list the files of {url}: {error}")]
    #[diagnostic(code(ERR_PNPM_TOOL_ARCHIVE_UNREADABLE))]
    ListArchive {
        url: String,
        #[error(source)]
        error: Arc<dyn std::error::Error + Send + Sync>,
    },

    #[diagnostic(transparent)]
    Release(#[error(source)] ReleaseError),
}
