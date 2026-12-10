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
