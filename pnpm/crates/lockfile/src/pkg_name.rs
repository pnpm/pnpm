use derive_more::{
    Display,
    Error,
};
use pipe_trait::Pipe;
use pnpm_pkg_name_split::{
    ScopeSplit,
    SplitScopeError,
    split_scope,
};
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    borrow::Cow,
    fmt,
    str::FromStr,
};

/// Represent the name of an npm package.
///
/// Syntax:
/// * Without scope: `{bare}`
/// * With scope: `@{scope}/bare`
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "Cow<'de, str>", into = "String")]
pub struct PkgName {
    /// The scope (if any) without the `@` prefix.
    pub scope: Option<String>,
    /// Either the whole package name (if without scope) or the bare name after the separator (if with scope).
    pub bare: String,
}

/// Error when parsing [`PkgName`] from a string input.
#[derive(Debug, Display, Error)]
pub enum ParsePkgNameError {
    #[display("Missing bare name")]
    MissingName,
    #[display("Name is empty")]
    EmptyName,
}

impl PkgName {
    /// Borrow the `(scope, bare)` parts of this package name.
    #[must_use]
    pub fn as_parts(&self) -> (Option<&str>, &str) {
        (self.scope.as_deref(), self.bare.as_str())
    }

    /// Split `input` into `(scope, bare)` without allocating, rejecting the
    /// same malformed names as [`PkgName::parse`].
    pub fn split(input: &str) -> Result<(Option<&str>, &str), ParsePkgNameError> {
        match split_scope(input) {
            Ok(ScopeSplit::Scoped { scope, bare }) => Ok((Some(scope.as_str()), bare)),
            Ok(ScopeSplit::Unscoped) => Ok((None, input)),
            Err(SplitScopeError::MissingBare) => Err(ParsePkgNameError::MissingName),
            Err(SplitScopeError::Empty) => Err(ParsePkgNameError::EmptyName),
        }
    }

    /// Parse [`PkgName`] from a string input.
    pub fn parse<Input>(input: Input) -> Result<Self, ParsePkgNameError>
    where
        Input: Into<String> + AsRef<str>,
    {
        match split_scope(input.as_ref()) {
            Ok(ScopeSplit::Scoped { scope, bare }) => {
                let scope = scope.as_str().to_string().pipe(Some);
                let bare = bare.to_string();
                Ok(PkgName { scope, bare })
            }
            Ok(ScopeSplit::Unscoped) => {
                let scope = None;
                let bare = input.into();
                Ok(PkgName { scope, bare })
            }
            Err(SplitScopeError::MissingBare) => Err(ParsePkgNameError::MissingName),
            Err(SplitScopeError::Empty) => Err(ParsePkgNameError::EmptyName),
        }
    }
}

impl TryFrom<String> for PkgName {
    type Error = ParsePkgNameError;
    fn try_from(input: String) -> Result<Self, Self::Error> {
        PkgName::parse(input)
    }
}

impl<'a> TryFrom<Cow<'a, str>> for PkgName {
    type Error = ParsePkgNameError;
    fn try_from(input: Cow<'a, str>) -> Result<Self, Self::Error> {
        PkgName::parse(input)
    }
}

impl FromStr for PkgName {
    type Err = ParsePkgNameError;
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        PkgName::parse(input)
    }
}

impl fmt::Display for PkgName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let PkgName { scope, bare } = self;
        if let Some(scope) = scope {
            write!(f, "@{scope}/")?;
        }
        write!(f, "{bare}")
    }
}

impl From<PkgName> for String {
    fn from(value: PkgName) -> Self {
        value.to_string()
    }
}

#[cfg(test)]
mod tests;
