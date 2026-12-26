//! The direct dependencies an install keeps under the `<project>><dependency>`
//! `--filter` selectors of [`Config::dependency_filters`].

use super::{
    filter_graphs,
    filter_graphs::{
        FilterGraphs,
        build_filter_graphs,
        selector_filter_options,
    },
};
use crate::cli_args::dependency_selector::{
    DependencyGroupSelector,
    split_dependency_selector,
};
use pnpm_config::{
    Config,
    FilterSource,
};
use pnpm_package_manager::{
    DirectDependencyFilter,
    DirectDependencyRule,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_workspace::Project;
use pnpm_workspace_projects_filter::{
    FilterWorkspaceProjectsOptions,
    ProjectSelector,
    parse_project_selector,
};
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

/// The projects an install narrows to some direct dependencies.
pub(crate) struct NarrowedInstall<'a> {
    pub(crate) projects: &'a [Project],
    pub(crate) install_dirs: &'a HashSet<PathBuf>,
}

/// The direct dependencies each project of `install.install_dirs` keeps.
///
/// - A project a selector without a dependency part selects keeps every
///   direct dependency. The dependency selectors that select it still have to
///   match one of them.
/// - Any other project keeps the direct dependencies that a dependency
///   selector selecting it names, and none if no such selector selects it.
pub(crate) fn direct_dependency_filter(
    install: &NarrowedInstall<'_>,
    config: &Config,
    prefix: &Path,
) -> miette::Result<DirectDependencyFilter> {
    let graphs = build_filter_graphs(install.projects, config, prefix)?;
    let rules = dependency_rules(config, prefix)?;
    let whole_selectors = whole_project_selectors(config, prefix);
    let every_selector: Vec<ProjectSelector> = whole_selectors
        .iter()
        .chain(rules.iter().map(|(selector, _)| selector))
        .cloned()
        .collect();
    let walk_opts = selector_filter_options(&graphs.all, &every_selector, config, prefix)?;
    let keeps_everything = whole_project_dirs(&graphs, &whole_selectors, &walk_opts)?;
    let mut filter = DirectDependencyFilter::default();
    for (_, rule) in &rules {
        filter.require(rule);
    }
    let mut rules_by_dir = rules_by_dir(&graphs, rules, &walk_opts)?;
    for dir in install.install_dirs {
        let mut rules = rules_by_dir.remove(dir).unwrap_or_default();
        if keeps_everything.contains(dir) {
            if rules.is_empty() {
                continue;
            }
            rules.push(DirectDependencyRule::every());
        }
        filter.restrict(dir.clone(), rules);
    }
    Ok(filter)
}

/// Each of [`Config::dependency_filters`] that names dependencies, as its
/// project selector and the rule it applies to the projects that selector
/// selects.
fn dependency_rules(
    config: &Config,
    prefix: &Path,
) -> miette::Result<Vec<(ProjectSelector, DirectDependencyRule)>> {
    let mut rules = Vec::with_capacity(config.dependency_filters.len());
    for filter in config.dependency_filters.iter().filter(|filter| filter.names_dependencies) {
        let raw = filter.selector.as_str();
        let split = split_dependency_selector(raw)?;
        let dependencies = split.dependencies.expect("only dependency selectors are recorded");
        let rule = DirectDependencyRule::new(
            Arc::from(raw),
            dependencies.name_pattern.as_deref(),
            dependencies.group.map(dependency_group),
        );
        rules.push((parse_project_selector(split.project, prefix), rule));
    }
    Ok(rules)
}

/// The projects `whole_selectors` select. A list of exclusions alone
/// selects none, rather than every project but the excluded ones.
fn whole_project_dirs(
    graphs: &FilterGraphs<'_>,
    whole_selectors: &[ProjectSelector],
    walk_opts: &FilterWorkspaceProjectsOptions,
) -> miette::Result<HashSet<PathBuf>> {
    if whole_selectors.iter().all(|selector| selector.exclude) {
        return Ok(HashSet::new());
    }
    let selected =
        filter_graphs(&graphs.all, graphs.prod_all.as_ref(), whole_selectors, walk_opts)?;
    Ok(selected.selected_projects.into_iter().collect())
}

/// The rules each project gets. Selectors that share a project part, such as
/// `.>vale` and `.>cargo-nextest`, select their projects once.
fn rules_by_dir(
    graphs: &FilterGraphs<'_>,
    rules: Vec<(ProjectSelector, DirectDependencyRule)>,
    walk_opts: &FilterWorkspaceProjectsOptions,
) -> miette::Result<HashMap<PathBuf, Vec<DirectDependencyRule>>> {
    let mut selected: Vec<(ProjectSelector, Vec<PathBuf>)> = Vec::new();
    let mut by_dir: HashMap<PathBuf, Vec<DirectDependencyRule>> = HashMap::new();
    for (selector, rule) in rules {
        let dirs = if let Some((_, dirs)) = selected
            .iter()
            .find(|(known, _)| *known == selector)
        {
            dirs.clone()
        } else {
            let dirs = filter_graphs(
                &graphs.all,
                graphs.prod_all.as_ref(),
                std::slice::from_ref(&selector),
                walk_opts,
            )?
            .selected_projects;
            selected.push((selector, dirs.clone()));
            dirs
        };
        for dir in dirs {
            by_dir
                .entry(dir)
                .or_default()
                .push(rule.clone());
        }
    }
    Ok(by_dir)
}

/// The `--filter` / `--filter-prod` selectors that name no dependencies, in
/// evaluation order. The `--filter` entries line up with
/// [`Config::dependency_filters`].
fn whole_project_selectors(config: &Config, prefix: &Path) -> Vec<ProjectSelector> {
    let mut filters = config.dependency_filters.iter();
    config
        .ordered_filters()
        .into_iter()
        .filter(|(source, _)| {
            *source == FilterSource::FilterProd
                || filters.next().is_none_or(|filter| !filter.names_dependencies)
        })
        .map(|(source, filter)| {
            let mut selector = parse_project_selector(filter, prefix);
            selector.follow_prod_deps_only = source == FilterSource::FilterProd;
            selector
        })
        .collect()
}

fn dependency_group(group: DependencyGroupSelector) -> DependencyGroup {
    match group {
        DependencyGroupSelector::Prod => DependencyGroup::Prod,
        DependencyGroupSelector::Dev => DependencyGroup::Dev,
        DependencyGroupSelector::Optional => DependencyGroup::Optional,
    }
}
