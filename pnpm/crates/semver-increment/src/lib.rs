//! The next major, minor and patch releases of a version that `node_semver`
//! parsed.
//!
//! [`ParsedVersion`] holds a version that [`Version::parse`] returned. The
//! parser accepts no major, minor or patch number above
//! [`node_semver::MAX_SAFE_INTEGER`], and the type carries that bound as its
//! invariant. The bound is what keeps an increment from overflowing: on a
//! [`Version`] built field by field, `u64::MAX + 1` panics in a debug build
//! and wraps to 0 in a release build.
//!
//! Creusot proves, see `pnpm/VERIFICATION.md`, that no function here panics,
//! and that each release that [`ParsedVersion::next_major`],
//! [`ParsedVersion::next_minor`] and [`ParsedVersion::next_patch`] return
//! has the numbers its name says, no prerelease and no build metadata, and
//! comes after the version in the order of [`Version`]'s [`Ord`]. The
//! theorems state that the three releases come in that order: the next patch
//! release, then the next minor, then the next major.

#[cfg(creusot)]
pub mod logic;

#[cfg(creusot)]
use creusot_std::macros::{
    ensures,
    requires,
};
use node_semver::{
    SemverError,
    Version,
};
#[cfg(creusot)]
use pnpm_creusot_models::node_semver_model::{
    has_safe_numbers,
    precedence,
};
use std::str::FromStr;

/// A version that [`Version::parse`] returned, so its major, minor and patch
/// numbers are at most [`node_semver::MAX_SAFE_INTEGER`].
#[derive(Debug)]
pub struct ParsedVersion(Version);

impl ParsedVersion {
    /// The only constructor, private for the reason `pnpm/VERIFICATION.md`
    /// gives.
    #[cfg_attr(creusot, requires(has_safe_numbers(version)))]
    #[cfg_attr(creusot, ensures(result@ == version))]
    fn new(version: Version) -> Self {
        ParsedVersion(version)
    }

    /// Parse `text` as [`Version::parse`] does.
    pub fn parse(text: &str) -> Result<Self, SemverError> {
        match Version::parse(text) {
            Ok(version) => Ok(Self::new(version)),
            Err(error) => Err(error),
        }
    }

    /// The parsed version.
    #[cfg_attr(creusot, ensures(*result == self@))]
    #[must_use]
    pub fn version(&self) -> &Version {
        &self.0
    }

    /// The parsed version.
    #[cfg_attr(creusot, ensures(result == self@))]
    #[must_use]
    pub fn into_version(self) -> Version {
        self.0
    }

    /// The first release of the next major version: `{major + 1}.0.0`.
    #[cfg_attr(creusot, ensures(result.major@ == self@.major@ + 1
        && result.minor@ == 0 && result.patch@ == 0
        && result.pre_release@.len() == 0 && result.build@.len() == 0))]
    #[cfg_attr(creusot, ensures(precedence(self@) < precedence(result)))]
    #[must_use]
    pub fn next_major(&self) -> Version {
        Version::new(self.0.major + 1, 0, 0)
    }

    /// The first release of the next minor version:
    /// `{major}.{minor + 1}.0`.
    #[cfg_attr(creusot, ensures(result.major@ == self@.major@
        && result.minor@ == self@.minor@ + 1 && result.patch@ == 0
        && result.pre_release@.len() == 0 && result.build@.len() == 0))]
    #[cfg_attr(creusot, ensures(precedence(self@) < precedence(result)))]
    #[must_use]
    pub fn next_minor(&self) -> Version {
        Version::new(self.0.major, self.0.minor + 1, 0)
    }

    /// The next patch release: `{major}.{minor}.{patch + 1}`.
    #[cfg_attr(creusot, ensures(result.major@ == self@.major@
        && result.minor@ == self@.minor@ && result.patch@ == self@.patch@ + 1
        && result.pre_release@.len() == 0 && result.build@.len() == 0))]
    #[cfg_attr(creusot, ensures(precedence(self@) < precedence(result)))]
    #[must_use]
    pub fn next_patch(&self) -> Version {
        Version::new(self.0.major, self.0.minor, self.0.patch + 1)
    }
}

impl FromStr for ParsedVersion {
    type Err = SemverError;

    fn from_str(text: &str) -> Result<Self, SemverError> {
        Self::parse(text)
    }
}

#[cfg(test)]
mod tests;
#[cfg(creusot)]
#[expect(dead_code, reason = "a theorem is proved, never called")]
mod theorems;
