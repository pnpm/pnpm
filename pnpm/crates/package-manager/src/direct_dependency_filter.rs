//! Narrows a dependency-filtered install, such as
//! `pnpm install --filter 'app>eslint'`, to some direct dependencies of the
//! selected importers.

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_lockfile::Lockfile;
use pnpm_matcher::{
    Matcher,
    create_matcher,
};
use pnpm_package_manifest::DependencyGroup;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    sync::Arc,
};

/// Keeps a direct dependency whose alias matches the name pattern and that
/// sits in the group. A `None` part matches every dependency.
#[derive(Clone)]
pub struct DirectDependencyRule {
    /// The `--filter` selector the rule comes from.
    selector: Arc<str>,
    name: Option<Matcher>,
    group: Option<DependencyGroup>,
}

impl DirectDependencyRule {
    #[must_use]
    pub fn new(
        selector: Arc<str>,
        name_pattern: Option<&str>,
        group: Option<DependencyGroup>,
    ) -> Self {
        DirectDependencyRule {
            selector,
            name: name_pattern.map(|pattern| create_matcher(&[pattern.to_string()])),
            group,
        }
    }

    fn matches(&self, group: DependencyGroup, alias: &str) -> bool {
        self.group.is_none_or(|wanted| wanted == group)
            && self.name
                .as_ref()
                .is_none_or(|name| name.matches(alias))
    }
}

/// A dependency selector that matches no direct dependency of the projects
/// it selects.
#[derive(Debug, Display, Error, Diagnostic)]
#[display(r#"The "{selector}" selector matches no direct dependency in the lockfile"#)]
#[diagnostic(code(ERR_PNPM_NO_MATCHING_DEPENDENCY))]
pub struct UnmatchedDependencySelector {
    #[error(not(source))]
    pub selector: String,
}

/// The direct dependencies each importer of a dependency-filtered install
/// keeps. An importer the filter has no entry for keeps every direct
/// dependency. One with an empty rule list keeps none.
#[derive(Default, Clone)]
pub struct DirectDependencyFilter {
    importers: HashMap<String, Vec<DirectDependencyRule>>,
}

impl DirectDependencyFilter {
    /// Narrow the importer `importer_id` to the dependencies that match one
    /// of `rules`.
    pub fn restrict(&mut self, importer_id: String, rules: Vec<DirectDependencyRule>) {
        self.importers
            .entry(importer_id)
            .or_default()
            .extend(rules);
    }

    /// `lockfile` with each restricted importer's direct dependencies
    /// narrowed. The packages stay, so a walk from the importers decides
    /// what is installed.
    pub fn narrow(&self, lockfile: &Lockfile) -> Result<Lockfile, UnmatchedDependencySelector> {
        let mut narrowed = lockfile.clone();
        let mut matched: HashSet<&str> = HashSet::new();
        for (importer_id, rules) in &self.importers {
            let Some(importer) = narrowed.importers.get_mut(importer_id) else { continue };
            importer.retain_dependencies(|group, alias| {
                let alias = alias.to_string();
                let mut kept = false;
                for rule in rules
                    .iter()
                    .filter(|rule| rule.matches(group, &alias))
                {
                    matched.insert(&rule.selector);
                    kept = true;
                }
                kept
            });
        }
        let unmatched = self.importers
            .values()
            .flatten()
            .find(|rule| !matched.contains(&*rule.selector));
        match unmatched {
            Some(rule) => Err(UnmatchedDependencySelector { selector: rule.selector.to_string() }),
            None => Ok(narrowed),
        }
    }
}

#[cfg(test)]
mod tests;
