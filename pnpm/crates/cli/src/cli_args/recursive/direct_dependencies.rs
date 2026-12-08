//! The direct dependencies an install keeps under the `<project>><dependency>`
//! `--filter` selectors of [`Config::dependency_filters`].

use super::{
    Config,
    FilterSource,
    Project,
    ProjectSelector,
    filter_graphs,
    filter_graphs::{
        FilterGraphs,
        build_filter_graphs,
        selector_filter_options,
    },
    importer_id_from_root_dir,
    parse_project_selector,
};
use crate::cli_args::dependency_selector::{
    DependencyGroupSelector,
    split_dependency_selector,
};
use pnpm_package_manager::{
    DirectDependencyFilter,
    DirectDependencyRule,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_workspace_projects_filter::FilterWorkspaceProjectsOptions;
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
    pub(crate) workspace_root: &'a Path,
    pub(crate) install_dirs: &'a HashSet<PathBuf>,
}

/// The direct dependencies each project of `install.install_dirs` keeps.
///
/// - A project a selector without a dependency part selects keeps every
///   direct dependency.
/// - Any other project keeps the direct dependencies that a dependency
///   selector selecting it names, and none if no such selector selects it.
pub(crate) fn direct_dependency_filter(
    install: &NarrowedInstall<'_>,
    config: &Config,
    prefix: &Path,
) -> miette::Result<DirectDependencyFilter> {
    let graphs = build_filter_graphs(install.projects, config, prefix)?;
    let rules = dependency_rules(config, prefix)?;
    let whole_selectors = whole_project_selectors(config, &config.dependency_filters, prefix);
    let every_selector: Vec<ProjectSelector> = whole_selectors
        .iter()
        .chain(rules.iter().map(|(selector, _)| selector))
        .cloned()
        .collect();
    let walk_opts = selector_filter_options(&graphs.all, &every_selector, config, prefix)?;
    let keeps_everything = whole_project_dirs(&graphs, &whole_selectors, &walk_opts)?;
    let mut rules_by_dir = rules_by_dir(&graphs, rules, &walk_opts)?;
    let mut filter = DirectDependencyFilter::default();
    for dir in install.install_dirs
        .iter()
        .filter(|dir| !keeps_everything.contains(*dir))
    {
        filter.restrict(
            importer_id_from_root_dir(install.workspace_root, dir),
            rules_by_dir.remove(dir).unwrap_or_default(),
        );
    }
    Ok(filter)
}

/// Each of [`Config::dependency_filters`] as its project selector and the
/// rule it applies to the projects that selector selects.
fn dependency_rules(
    config: &Config,
    prefix: &Path,
) -> miette::Result<Vec<(ProjectSelector, DirectDependencyRule)>> {
    let mut rules = Vec::with_capacity(config.dependency_filters.len());
    for raw in &config.dependency_filters {
        let split = split_dependency_selector(raw)?;
        let dependencies = split.dependencies.expect("only dependency selectors are recorded");
        let rule = DirectDependencyRule::new(
            Arc::from(raw.as_str()),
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

fn rules_by_dir(
    graphs: &FilterGraphs<'_>,
    rules: Vec<(ProjectSelector, DirectDependencyRule)>,
    walk_opts: &FilterWorkspaceProjectsOptions,
) -> miette::Result<HashMap<PathBuf, Vec<DirectDependencyRule>>> {
    let mut by_dir: HashMap<PathBuf, Vec<DirectDependencyRule>> = HashMap::new();
    for (selector, rule) in rules {
        let selected =
            filter_graphs(&graphs.all, graphs.prod_all.as_ref(), &[selector], walk_opts)?;
        for dir in selected.selected_projects {
            by_dir
                .entry(dir)
                .or_default()
                .push(rule.clone());
        }
    }
    Ok(by_dir)
}

/// The `--filter` / `--filter-prod` selectors that name no dependencies.
/// The project parts of `dependency_filters` are the `--filter` entries
/// left out, one entry each.
fn whole_project_selectors(
    config: &Config,
    dependency_filters: &[String],
    prefix: &Path,
) -> Vec<ProjectSelector> {
    let mut project_parts: Vec<&str> = dependency_filters
        .iter()
        .map(|raw| split_dependency_selector(raw))
        .filter_map(Result::ok)
        .map(|split| split.project)
        .collect();
    config
        .ordered_filters()
        .into_iter()
        .filter(|(source, filter)| {
            let is_project_part = *source == FilterSource::Filter
                && project_parts
                    .iter()
                    .position(|part| part == filter)
                    .map(|index| project_parts.swap_remove(index))
                    .is_some();
            !is_project_part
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
