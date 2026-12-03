//! What the `ghReleaseTools` setting says about a `gh-release:` tool.
//!
//! The fields are those of an
//! [aqua registry](https://github.com/aquaproj/aqua-registry) entry, spelled
//! as the registry spells them, so an entry that works can be submitted to
//! the registry as it is. Only the fields that choose among the assets of
//! the tool's own releases are read: a `gh-release:` tool never downloads
//! from another source.

use std::collections::BTreeMap;

use serde::{
    Deserialize,
    Serialize,
};

/// The entry of one repository. A field left out keeps what pnpm finds by
/// the names of the release's assets and the files of its archives.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::too_many_struct_fields,
        reason = "The fields mirror those of an aqua registry entry."
    )
)]
pub struct ReleaseToolEntry {
    /// What a release tag has before its version: `widget-` for
    /// `widget-1.2.3`. A tag without it is not a version of the tool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_prefix: Option<String>,
    /// The platforms the tool is installed on, each an operating system, an
    /// architecture, `<system>/<architecture>`, or `all`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supported_envs: Option<Vec<String>>,
    /// The template of the asset's file name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// The archive format, which the asset's name gives when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// `false` keeps `asset` as written when `format` is set. Otherwise the
    /// format is appended to a name that lacks an archive extension.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub append_ext: Option<bool>,
    /// `false` keeps the names of a Windows asset and its programs as
    /// written. Otherwise `.exe` is appended to one without an extension.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete_windows_ext: Option<bool>,
    /// The tool's commands. Without them the command is the dependency's
    /// alias, and pnpm finds its program in the archive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<ReleaseToolFile>>,
    /// What `{{.OS}}` and `{{.Arch}}` render in place of the registry's
    /// names: `amd64: x86_64`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacements: Option<BTreeMap<String, String>>,
    /// The fields of single platforms. The first item that names a platform
    /// applies to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overrides: Option<Vec<ReleaseToolOverride>>,
}

/// The fields of the platforms `goos` and `goarch` name. A condition left
/// out holds for every platform.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReleaseToolOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goos: Option<ReleaseToolSystem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goarch: Option<ReleaseToolArchitecture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub append_ext: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub complete_windows_ext: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<ReleaseToolFile>>,
    /// Added to the entry's own replacements.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacements: Option<BTreeMap<String, String>>,
}

/// One command of a tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseToolFile {
    pub name: String,
    /// The template of the program's path in the archive. Without it the
    /// program is named after the command, at the top of the archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
}

/// An operating system pnpm installs tools on, in the registry's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseToolSystem {
    Linux,
    Darwin,
    Windows,
}

/// An architecture pnpm installs tools on, in the registry's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseToolArchitecture {
    Amd64,
    Arm64,
}

#[cfg(test)]
mod tests;
