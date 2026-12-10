//! The `<project>><dependency>` form of a `--filter` selector, which narrows
//! an install of the selected projects to some of their direct
//! dependencies. The grammar follows the `parent>child` form and the
//! `:prod` / `:optional` pseudo-selectors of `overrides`, with `:dev` added
//! and the dependency name optional when a pseudo-selector is given.

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config_parse_overrides::strip_pseudo_selector;

/// The dependency group a `:prod`, `:dev`, or `:optional` pseudo-selector
/// names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DependencyGroupSelector {
    Prod,
    Dev,
    Optional,
}

/// The direct dependencies one `--filter` selector keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DependencySelector {
    /// Name or glob the dependency's alias matches. `None` matches every
    /// name.
    pub(crate) name_pattern: Option<String>,
    /// `None` matches every group.
    pub(crate) group: Option<DependencyGroupSelector>,
}

/// A `--filter` selector split into its project part and the dependency
/// selector after the `>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SplitSelector<'selector> {
    pub(crate) project: &'selector str,
    pub(crate) dependencies: Option<DependencySelector>,
}

#[derive(Debug, Display, Error, Diagnostic, PartialEq, Eq)]
#[display(r#"Invalid dependency selector "{selector}": {reason}"#)]
#[diagnostic(
    code(ERR_PNPM_INVALID_DEPENDENCY_SELECTOR),
    help(
        "Write <project>><dependency>, where <dependency> is a name or glob, optionally followed by :prod, :dev, or :optional"
    )
)]
pub(crate) struct InvalidDependencySelector {
    #[error(not(source))]
    pub(crate) selector: String,
    #[error(not(source))]
    pub(crate) reason: &'static str,
}

/// Split `raw` at its first `>` outside a `{<dir>}` or `[<since>]` group. A
/// selector without one has no dependency part.
pub(crate) fn split_dependency_selector(
    raw: &str,
) -> Result<SplitSelector<'_>, InvalidDependencySelector> {
    let invalid = |reason| InvalidDependencySelector { selector: raw.to_string(), reason };
    let Some(delimiter) = dependency_delimiter(raw) else {
        return Ok(SplitSelector { project: raw, dependencies: None });
    };
    let (project, dependency) = (&raw[..delimiter], &raw[delimiter + 1..]);
    if project.is_empty() {
        return Err(invalid("it names no project"));
    }
    if project.starts_with('!') {
        return Err(invalid("an excluding selector cannot select dependencies"));
    }
    let (name, group) = strip_pseudo_selector(
        dependency,
        &[
            (":prod", DependencyGroupSelector::Prod),
            (":dev", DependencyGroupSelector::Dev),
            (":optional", DependencyGroupSelector::Optional),
        ],
    );
    if name.is_empty() && group.is_none() {
        return Err(invalid("it names no dependency"));
    }
    let unscoped = name.strip_prefix('@').unwrap_or(name);
    if unscoped.contains(['>', '@', ':']) {
        return Err(invalid("a dependency is selected by its name only"));
    }
    Ok(SplitSelector {
        project,
        dependencies: Some(DependencySelector {
            name_pattern: (!name.is_empty()).then(|| name.to_string()),
            group,
        }),
    })
}

/// `project`, a project selector, with a directory that contains a `>`
/// enclosed in `{...}`, so the `>` does not split a selector it starts.
pub(crate) fn protect_dependency_delimiter(project: &str) -> String {
    if dependency_delimiter(project).is_none() {
        return project.to_string();
    }
    let exclude = if project.starts_with('!') { "!" } else { "" };
    let project = &project[exclude.len()..];
    let leading = ["...^", "..."]
        .into_iter()
        .find(|modifier| project.starts_with(modifier))
        .unwrap_or_default();
    let rest = &project[leading.len()..];
    let trailing = ["^...", "..."]
        .into_iter()
        .find(|modifier| rest.ends_with(modifier))
        .unwrap_or_default();
    let location = &rest[..rest.len() - trailing.len()];
    // A bare directory selector ignores `...` and `^`, which the braced form
    // honors, so they are left out.
    format!("{exclude}{{{location}}}")
}

/// The byte offset of the first `>` that no `{...}` or `[...]` group
/// encloses.
fn dependency_delimiter(raw: &str) -> Option<usize> {
    let mut depth = 0_usize;
    for (offset, byte) in raw.bytes().enumerate() {
        match byte {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b'>' if depth == 0 => return Some(offset),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests;
