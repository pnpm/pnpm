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
    /// crate. A name starts with an ASCII letter and has ASCII letters,
    /// digits, `-`, and `_`.
    #[must_use]
    pub fn parse(bare_specifier: &'a str) -> Option<Self> {
        let request = bare_specifier.strip_prefix(CRATE_PROTOCOL)?;
        let (name, requirement) = request
            .split_once('@')
            .unwrap_or((request, ""));
        is_crate_name(name).then_some(Self { name, requirement })
    }

    /// The version part of the crate's lockfile key for `version`, without
    /// the protocol: `cargo-nextest@0.9.100`. The alias a crate is listed
    /// under need not be its name.
    #[must_use]
    pub fn locked_version(&self, version: &str) -> String {
        format!("{}@{version}", self.name)
    }

    /// The specifier that selects `requirement` of this crate.
    #[must_use]
    pub fn with_requirement(&self, requirement: &str) -> String {
        format!("{CRATE_PROTOCOL}{}@{requirement}", self.name)
    }
}

fn is_crate_name(name: &str) -> bool {
    name.len() <= MAX_NAME_LENGTH
        && name.starts_with(|character: char| character.is_ascii_alphabetic())
        && name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
}

#[cfg(test)]
mod tests;
