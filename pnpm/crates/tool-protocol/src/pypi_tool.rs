//! The request for a tool that pnpm installs from the wheels of a Python
//! distribution: `pypi:<name>@<specifiers>`.

use pep440_rs::{
    Version,
    VersionSpecifiers,
    VersionSpecifiersParseError,
};
use pep508_rs::PackageName;
use std::str::FromStr;

/// The protocol of a Python distribution whose commands are a project's tool.
pub const PYPI_PROTOCOL: &str = "pypi:";

/// A Python distribution that a specifier asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PypiToolRequest<'a> {
    /// The distribution's name, as the specifier spells it.
    pub name: &'a str,
    /// PEP 440 version specifiers, or nothing for the newest stable
    /// version. See [`pypi_version_specifiers`].
    pub specifiers: &'a str,
}

impl<'a> PypiToolRequest<'a> {
    /// `None` when `bare_specifier` is not a `pypi:` specifier that names a
    /// distribution.
    #[must_use]
    pub fn parse(bare_specifier: &'a str) -> Option<Self> {
        let request = bare_specifier.strip_prefix(PYPI_PROTOCOL)?;
        let (name, specifiers) = request
            .split_once('@')
            .unwrap_or((request, ""));
        // An empty name normalizes without an error.
        (!name.is_empty() && PackageName::from_str(name).is_ok()).then_some(Self {
            name,
            specifiers,
        })
    }

    /// The request of a command-line selector and the alias it gives the
    /// tool: `lint@pypi:ruff@0.8.4`, or `pypi:ruff@0.8.4` without an alias.
    #[must_use]
    pub fn from_selector(selector: &'a str) -> Option<(Option<&'a str>, Self)> {
        let (alias, specifier) = crate::split_alias(selector, PYPI_PROTOCOL)?;
        Some((alias, Self::parse(specifier)?))
    }

    /// The name every spelling of this distribution's name normalizes to,
    /// which is the name of its lockfile key.
    #[must_use]
    pub fn normalized_name(&self) -> String {
        PackageName::from_str(self.name)
            .map(|name| name.to_string())
            .unwrap_or_else(|_| self.name.to_string())
    }
}

/// The PEP 440 version specifiers `specifiers` spells. A bare version
/// selects that release alone.
pub fn pypi_version_specifiers(
    specifiers: &str,
) -> Result<VersionSpecifiers, VersionSpecifiersParseError> {
    match Version::from_str(specifiers) {
        Ok(version) => VersionSpecifiers::from_str(&format!("=={version}")),
        Err(_) => VersionSpecifiers::from_str(specifiers),
    }
}

/// Whether `specifiers` admit `version`, as [`pypi_version_specifiers`]
/// reads them.
#[must_use]
pub fn pypi_specifiers_admit(specifiers: &str, version: &str) -> bool {
    let Ok(version) = Version::from_str(version) else {
        return false;
    };
    pypi_version_specifiers(specifiers).is_ok_and(|specifiers| specifiers.contains(&version))
}

#[cfg(test)]
mod tests;
