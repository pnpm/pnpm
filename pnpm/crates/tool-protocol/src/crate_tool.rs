//! The request for a tool that pnpm builds from the sources of a crate:
//! `crate:<name>@<requirement>`.

/// The protocol of a crate whose executables are a project's tool.
pub const CRATE_PROTOCOL: &str = "crate:";

/// The longest name the crates.io index accepts.
const MAX_NAME_LENGTH: usize = 64;

/// A crate that a specifier asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CrateToolRequest<'a> {
    /// The crate's name in the Cargo index.
    pub name: &'a str,
    /// A Cargo version requirement, or nothing for the newest stable
    /// version. A complete version selects that version alone, as it does
    /// for `cargo install`.
    pub requirement: &'a str,
}

impl<'a> CrateToolRequest<'a> {
    /// `None` when `bare_specifier` is not a `crate:` specifier that names a
    /// crate, by [`is_crate_name`].
    #[must_use]
    pub fn parse(bare_specifier: &'a str) -> Option<Self> {
        let request = bare_specifier.strip_prefix(CRATE_PROTOCOL)?;
        let (name, requirement) = request
            .split_once('@')
            .unwrap_or((request, ""));
        is_crate_name(name).then_some(Self { name, requirement })
    }

    /// The request of a command-line selector and the alias it gives the
    /// tool: `nextest@crate:cargo-nextest@0.9`, or `crate:cargo-nextest@0.9`
    /// without an alias.
    #[must_use]
    pub fn from_selector(selector: &'a str) -> Option<(Option<&'a str>, Self)> {
        if let Some(request) = Self::parse(selector) {
            return Some((None, request));
        }
        let start = selector
            .find(&format!("@{CRATE_PROTOCOL}"))
            .filter(|start| *start > 0)?;
        Some((Some(&selector[..start]), Self::parse(&selector[start + 1..])?))
    }
}

/// The Cargo version requirement `requirement` spells. A complete version
/// selects that release alone, as it does for `cargo install`.
pub fn crate_version_requirement(requirement: &str) -> Result<semver::VersionReq, semver::Error> {
    match semver::Version::parse(requirement) {
        Ok(version) => semver::VersionReq::parse(&format!("={version}")),
        Err(_) => semver::VersionReq::parse(requirement),
    }
}

/// Whether `name` is a crate name the crates.io index accepts: an ASCII
/// letter, then ASCII letters, digits, `-`, and `_`.
#[must_use]
pub fn is_crate_name(name: &str) -> bool {
    name.len() <= MAX_NAME_LENGTH
        && name.starts_with(|character: char| character.is_ascii_alphabetic())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

#[cfg(test)]
mod tests;
