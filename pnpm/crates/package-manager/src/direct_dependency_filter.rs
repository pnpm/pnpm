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
use pnpm_workspace::importer_id_from_root_dir;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// Keeps a direct dependency whose alias matches the name pattern and that
/// sits in the group. A `None` part matches every dependency.
#[derive(Clone)]
pub struct DirectDependencyRule {
    /// The `--filter` selector the rule comes from. `None` for
    /// [`Self::every`].
    selector: Option<Arc<str>>,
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
            selector: Some(selector),
            name: name_pattern.map(|pattern| create_matcher(&[pattern.to_string()])),
            group,
        }
    }

    /// Keeps every direct dependency, for a project that a selector without
    /// a dependency part also selects.
    #[must_use]
    pub fn every() -> Self {
        DirectDependencyRule { selector: None, name: None, group: None }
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

/// The direct dependencies each project of a dependency-filtered install
/// keeps. A project the filter has no entry for keeps every direct
/// dependency. One with an empty rule list keeps none.
#[derive(Default, Clone)]
pub struct DirectDependencyFilter {
    projects: HashMap<PathBuf, Vec<DirectDependencyRule>>,
    /// The selectors that have to match a direct dependency, including
    /// those that select no project.
    required: Vec<Arc<str>>,
}

impl DirectDependencyFilter {
    /// Fail [`Self::narrow`] unless `rule`'s selector matches a direct
    /// dependency.
    pub fn require(&mut self, rule: &DirectDependencyRule) {
        self.required.extend(rule.selector.clone());
    }

    /// Narrow the project in `project_dir` to the dependencies that match
    /// one of `rules`.
    pub fn restrict(&mut self, project_dir: PathBuf, rules: Vec<DirectDependencyRule>) {
        self.projects
            .entry(project_dir)
            .or_default()
            .extend(rules);
    }

    /// `lockfile`, whose importer ids are relative to `lockfile_root`, with
    /// each restricted project's direct dependencies narrowed. The packages
    /// stay, so a walk from the importers decides what is installed.
    pub fn narrow(
        &self,
        lockfile: &Lockfile,
        lockfile_root: &Path,
    ) -> Result<Lockfile, UnmatchedDependencySelector> {
        let mut narrowed = lockfile.clone();
        let mut matched: HashSet<&str> = HashSet::new();
        for (project_dir, rules) in &self.projects {
            let importer_id = importer_id_from_root_dir(lockfile_root, project_dir);
            let Some(importer) = narrowed.importers.get_mut(&importer_id) else { continue };
            importer.retain_dependencies(|group, alias| {
                let alias = alias.to_string();
                let mut kept = false;
                for rule in rules
                    .iter()
                    .filter(|rule| rule.matches(group, &alias))
                {
                    matched.extend(rule.selector.as_deref());
                    kept = true;
                }
                kept
            });
        }
        let unmatched = self.required
            .iter()
            .map(AsRef::as_ref)
            .chain(
                self.projects
                    .values()
                    .flatten()
                    .filter_map(|rule| rule.selector.as_deref()),
            )
            .find(|selector| !matched.contains(selector));
        match unmatched {
            Some(selector) => Err(UnmatchedDependencySelector { selector: selector.to_string() }),
            None => Ok(narrowed),
        }
    }
}

#[cfg(test)]
mod tests;
