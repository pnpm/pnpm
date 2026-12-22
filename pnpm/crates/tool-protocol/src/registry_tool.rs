//! The request for a tool that pnpm installs from the files its publisher
//! releases: `aqua:<name>@<selector>` or `gh-release:<owner>/<repo>@<selector>`.

use std::borrow::Cow;

#[must_use]
pub fn is_two_part_tool_version(version: &str) -> bool {
    let numeric = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    version
        .split_once('.')
        .is_some_and(|(major, minor)| numeric(major) && numeric(minor))
}

/// Supply a zero patch for comparisons only. Downloads and lockfile entries
/// use the version as published.
#[must_use]
pub fn registry_tool_comparison_version(version: &str) -> Cow<'_, str> {
    if is_two_part_tool_version(version) {
        Cow::Owned(format!("{version}.0"))
    } else {
        Cow::Borrowed(version)
    }
}

/// The protocol of a tool of the [aqua registry](https://github.com/aquaproj/aqua-registry).
pub const AQUA_PROTOCOL: &str = "aqua:";

/// The protocol of a tool installed from the assets of a repository's GitHub
/// releases, without a registry entry.
pub const GH_RELEASE_PROTOCOL: &str = "gh-release:";

/// Where a requested tool is described.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolSource {
    /// An entry of the aqua registry names the tool's downloads.
    Aqua,
    /// The tool's downloads are found by the names of its release assets.
    GitHubRelease,
}

impl ToolSource {
    /// The protocol of a specifier of this source, with its trailing `:`.
    #[must_use]
    pub const fn protocol(self) -> &'static str {
        match self {
            Self::Aqua => AQUA_PROTOCOL,
            Self::GitHubRelease => GH_RELEASE_PROTOCOL,
        }
    }
}

/// A tool that a specifier asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistryToolRequest<'a> {
    pub source: ToolSource,
    /// The tool's name in the registry, such as `jqlang/jq`, or the
    /// `<owner>/<repo>` of a GitHub repository.
    pub name: &'a str,
    /// A semver range, a version, a tag, or nothing for the newest version.
    pub selector: &'a str,
}

impl<'a> RegistryToolRequest<'a> {
    /// `None` when `bare_specifier` is not an `aqua:` or `gh-release:`
    /// specifier that names a tool. A name has segments of letters, digits,
    /// `.`, `_`, and `-`: at least two for `aqua:`, and exactly two for
    /// `gh-release:`.
    #[must_use]
    pub fn parse(bare_specifier: &'a str) -> Option<Self> {
        let (source, request) = [ToolSource::Aqua, ToolSource::GitHubRelease]
            .into_iter()
            .find_map(|source| Some((source, bare_specifier.strip_prefix(source.protocol())?)))?;
        let (name, selector) = request
            .split_once('@')
            .unwrap_or((request, ""));
        let is_segment = |segment: &str| {
            let is_allowed = |character: char| {
                character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-')
            };
            !segment.is_empty() && !segment.starts_with('.') && segment.chars().all(is_allowed)
        };
        let segments = name.split('/').count();
        let has_segment_count = match source {
            ToolSource::Aqua => segments >= 2,
            ToolSource::GitHubRelease => segments == 2,
        };
        (has_segment_count && name.split('/').all(is_segment)).then_some(Self {
            source,
            name,
            selector,
        })
    }

    /// The request of a command-line selector and the alias it gives the
    /// tool: `gh@aqua:cli/cli@2`, or `aqua:cli/cli@2` without an alias.
    #[must_use]
    pub fn from_selector(selector: &'a str) -> Option<(Option<&'a str>, Self)> {
        if let Some(request) = Self::parse(selector) {
            return Some((None, request));
        }
        [ToolSource::Aqua, ToolSource::GitHubRelease]
            .into_iter()
            .find_map(|source| {
                let start = selector
                    .find(&format!("@{}", source.protocol()))
                    .filter(|start| *start > 0)?;
                let alias = &selector[..start];
                Some((Some(alias), Self::parse(&selector[start + 1..])?))
            })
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
        format!("{}{}@{selector}", self.source.protocol(), self.name)
    }
}

#[cfg(test)]
mod tests;
