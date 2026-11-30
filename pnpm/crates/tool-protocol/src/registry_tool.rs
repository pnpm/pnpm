//! The request for a registry tool: `tool:<name>@<selector>`.

use crate::{
    RUNTIME_PROTOCOL,
    TOOL_PROTOCOL,
    strip_tool_protocol,
};

/// The tools pnpm has a resolver of its own for. A dependency of one of
/// these names is never a registry tool, whatever its specifier holds: a
/// Node.js release channel, `node@tool:rc/24`, also has a slash in it.
pub const BUILT_IN_TOOLS: [&str; 4] = ["node", "deno", "bun", "yarn"];

/// A tool of the tool registry that a specifier asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistryToolRequest<'a> {
    /// The tool's name in the registry, such as `jqlang/jq`.
    pub name: &'a str,
    /// A semver range, a version, a tag, or nothing for the newest version.
    pub selector: &'a str,
}

impl<'a> RegistryToolRequest<'a> {
    /// `None` when `bare_specifier` is not a `tool:` specifier that names a
    /// registry tool. A registry name has at least two segments, which is
    /// what tells it from the version of a built-in tool.
    #[must_use]
    pub fn parse(bare_specifier: &'a str) -> Option<Self> {
        let request = strip_tool_protocol(bare_specifier)?;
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

    /// The registry tool that the dependency `alias` asks for with
    /// `bare_specifier`. `None` for an alias pnpm has a resolver of its own
    /// for.
    #[must_use]
    pub fn of_dependency(alias: &str, bare_specifier: &'a str) -> Option<Self> {
        if BUILT_IN_TOOLS.contains(&alias) {
            return None;
        }
        Self::parse(bare_specifier)
    }

    /// The request of a command-line selector and the alias it gives the
    /// tool: `gh@tool:cli/cli@2`, or `tool:cli/cli@2` without an alias.
    #[must_use]
    pub fn from_selector(selector: &'a str) -> Option<(Option<&'a str>, Self)> {
        if let Some(request) = Self::parse(selector) {
            return Some((None, request));
        }
        [TOOL_PROTOCOL, RUNTIME_PROTOCOL]
            .into_iter()
            .find_map(|protocol| {
                let start = selector
                    .find(&format!("@{protocol}"))
                    .filter(|start| *start > 0)?;
                let alias = &selector[..start];
                let request = Self::of_dependency(alias, &selector[start + 1..])?;
                Some((Some(alias), request))
            })
    }

    /// The name the lockfile and the store know the tool by. A registry
    /// name is not a package name, because of its slashes, so the first
    /// segment becomes a scope: `jqlang/jq` is `@jqlang/jq`. Further
    /// segments are joined by `~`, which no segment holds.
    #[must_use]
    pub fn package_name(&self) -> String {
        let (owner, rest) = self.name
            .split_once('/')
            .unwrap_or((self.name, ""));
        format!("@{owner}/{}", rest.replace('/', "~"))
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
        format!("{TOOL_PROTOCOL}{}@{selector}", self.name)
    }
}

#[cfg(test)]
mod tests;
