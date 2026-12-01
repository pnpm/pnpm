//! The request for a tool of the aqua registry: `aqua:<name>@<selector>`.

/// The protocol of a tool of the [aqua registry](https://github.com/aquaproj/aqua-registry).
pub const AQUA_PROTOCOL: &str = "aqua:";

/// A tool of the aqua registry that a specifier asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistryToolRequest<'a> {
    /// The tool's name in the registry, such as `jqlang/jq`.
    pub name: &'a str,
    /// A semver range, a version, a tag, or nothing for the newest version.
    pub selector: &'a str,
}

impl<'a> RegistryToolRequest<'a> {
    /// `None` when `bare_specifier` is not an `aqua:` specifier that names a
    /// tool. A name has at least two segments of letters, digits, `.`, `_`,
    /// and `-`.
    #[must_use]
    pub fn parse(bare_specifier: &'a str) -> Option<Self> {
        let request = bare_specifier.strip_prefix(AQUA_PROTOCOL)?;
        let (name, selector) = request
            .split_once('@')
            .unwrap_or((request, ""));
        let is_segment = |segment: &str| {
            let is_allowed = |character: char| {
                character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
            };
            !segment.is_empty() && !segment.starts_with('.') && segment.chars().all(is_allowed)
        };
        (name.contains('/') && name.split('/').all(is_segment)).then_some(Self { name, selector })
    }

    /// The request of a command-line selector and the alias it gives the
    /// tool: `gh@aqua:cli/cli@2`, or `aqua:cli/cli@2` without an alias.
    #[must_use]
    pub fn from_selector(selector: &'a str) -> Option<(Option<&'a str>, Self)> {
        if let Some(request) = Self::parse(selector) {
            return Some((None, request));
        }
        let start = selector
            .find(&format!("@{AQUA_PROTOCOL}"))
            .filter(|start| *start > 0)?;
        let alias = &selector[..start];
        Some((Some(alias), Self::parse(&selector[start + 1..])?))
    }

    /// The version part of the tool's lockfile key for `version`, without
    /// the protocol: `jqlang/jq@1.8.2`. A registry name is not a package
    /// name, because of its slashes, so it qualifies the version the way a
    /// URL does for a git dependency. The package's own name is the alias
    /// it is installed under.
    #[must_use]
    pub fn locked_version(&self, version: &str) -> String {
        format!("{}@{version}", self.name)
    }

    /// The last segment of the name, which is the tool's command unless the
    /// registry says otherwise.
    #[must_use]
    pub fn short_name(&self) -> &'a str {
        self.name
            .rsplit('/')
            .next()
            .unwrap_or(self.name)
    }

    /// The specifier that selects `selector` of this tool.
    #[must_use]
    pub fn with_selector(&self, selector: &str) -> String {
        format!("{AQUA_PROTOCOL}{}@{selector}", self.name)
    }
}

#[cfg(test)]
mod tests;
