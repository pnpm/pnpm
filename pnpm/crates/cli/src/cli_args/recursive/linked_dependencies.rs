//! The workspace dependency edges that stay symlinks when
//! `injectWorkspacePackages` copies the rest
//! ([`Config::injects_workspace_copies`]).

use super::{
    dependencies::Reach,
    filter_graphs::{
        configured_overrides_rewriter,
        graph_options,
    },
};
use crate::cli_args::catalogs::{
    configured_catalogs,
    workspace_catalogs,
};
use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use pnpm_fs::lexical_normalize;
use pnpm_package_manager::{
    GraphPkg,
    VersionsOverrider,
};
use pnpm_resolving_deps_resolver::dependency_is_injected;
use pnpm_resolving_local_resolver::{
    WantedLocalDependency,
    linked_directory,
};
use pnpm_workspace_projects_graph::{
    CreateProjectsGraphOptions,
    DependencyGroups,
    DependencyRewriter,
    GraphProject,
    ProjectGraph,
    WorkspaceCatalogs,
    create_projects_graph,
};
use std::path::{
    Path,
    PathBuf,
};

/// The configured catalogs and `overrides` that [`LinkedEdges`] reads
/// specifiers through, and the graph of the edges a copy installs.
pub(super) struct LinkedEdgesConfig<'p> {
    catalogs: Catalogs,
    rewriter: Option<VersionsOverrider>,
    /// The full graph without dev edges: a copy installs its project's
    /// dependencies and optional dependencies.
    copied_graph: ProjectGraph<GraphPkg<'p>>,
}

impl<'p> LinkedEdgesConfig<'p> {
    pub(super) fn load(
        config: &Config,
        prefix: &Path,
        all: &ProjectGraph<GraphPkg<'p>>,
    ) -> miette::Result<Self> {
        let catalogs = configured_catalogs(config)?;
        let rewriter = configured_overrides_rewriter(config, &catalogs, prefix)?;
        let options = CreateProjectsGraphOptions {
            ignore_dev_deps: true,
            ..graph_options(config, &catalogs, rewriter.as_ref())
        };
        let packages = all
            .values()
            .map(|node| node.package)
            .collect();
        let copied_graph = create_projects_graph(packages, &options).graph;
        Ok(LinkedEdgesConfig { catalogs, rewriter, copied_graph })
    }

    pub(super) fn edges<'a>(&'a self, config: &'a Config) -> LinkedEdges<'a, 'p> {
        LinkedEdges {
            catalogs: workspace_catalogs(config, &self.catalogs),
            rewriter: self.rewriter.as_ref(),
            ignore_injected_markers: config.ignore_injected_markers,
            copied_graph: &self.copied_graph,
        }
    }
}

/// Tells the edges that link a directory in place from the copies, reading
/// each specifier once `overrides` and `catalog:` are applied, the way the
/// project's install reads it.
pub(super) struct LinkedEdges<'a, 'p> {
    catalogs: Option<WorkspaceCatalogs<'a>>,
    rewriter: Option<&'a VersionsOverrider>,
    ignore_injected_markers: bool,
    copied_graph: &'a ProjectGraph<GraphPkg<'p>>,
}

impl<'a> LinkedEdges<'a, '_> {
    /// The edges of the project at `parent_dir`, which the walk reached by
    /// `parent_reach`, each with how the project reaches it. `deps` are its
    /// edges in the full graph. A copy has only those of the graph without
    /// dev edges.
    pub(super) fn reach<'e>(
        &self,
        (parent_dir, parent_reach): (&Path, Reach),
        pkg: GraphPkg<'_>,
        deps: &'e [PathBuf],
    ) -> Vec<(&'e Path, Reach)>
    where
        'a: 'e,
    {
        let deps = match parent_reach {
            Reach::Linked => deps,
            Reach::Copied => self.copied_graph
                .get(parent_dir)
                .map(|node| node.dependencies.as_slice())
                .unwrap_or_default(),
        };
        if deps.is_empty() {
            return Vec::new();
        }
        let linked = self.linked_dependency_dirs(parent_dir, parent_reach, pkg);
        deps.iter()
            .map(|dep_dir| {
                let reach = if linked.contains(&lexical_normalize(dep_dir)) {
                    Reach::Linked
                } else {
                    Reach::Copied
                };
                (dep_dir.as_path(), reach)
            })
            .collect()
    }

    /// The directories the project at `parent_dir` links in place. A copy
    /// declares no dev dependencies, so a dev `link:` alias cannot mark one
    /// of its other edges as linked.
    fn linked_dependency_dirs(
        &self,
        parent_dir: &Path,
        parent_reach: Reach,
        pkg: GraphPkg<'_>,
    ) -> rustc_hash::FxHashSet<PathBuf> {
        let mut groups = pkg.dependency_groups(false);
        if let Some(rewriter) = self.rewriter {
            rewriter.rewrite_dependencies(&pkg, &mut groups);
        }
        let DependencyGroups { peer, dev, optional, prod } = groups;
        let dev = dev.filter(|_| parent_reach == Reach::Linked);
        [peer, dev.unwrap_or_default(), optional, prod]
            .into_iter()
            .flatten()
            .filter_map(|(dep_name, spec)| {
                let injected = !self.ignore_injected_markers
                    && dependency_is_injected(pkg.project.manifest.value(), &dep_name);
                let resolved = resolve_catalog_spec(parent_dir, dep_name, &spec, self.catalogs);
                let wanted =
                    WantedLocalDependency { bare_specifier: resolved.unwrap_or(spec), injected };
                Some(lexical_normalize(&linked_directory(&wanted, parent_dir)?))
            })
            .collect()
    }
}

fn resolve_catalog_spec(
    consumer_dir: &Path,
    dep_name: String,
    raw_spec: &str,
    catalogs: Option<WorkspaceCatalogs<'_>>,
) -> Option<String> {
    let catalogs = catalogs?;
    if !raw_spec.starts_with("catalog:") {
        return None;
    }
    let wanted = WantedDependency { alias: dep_name, bare_specifier: raw_spec.to_string() };
    let anchor = CatalogAnchor::Reanchor {
        workspace_dir: catalogs.workspace_dir,
        consumer_dir: Some(consumer_dir),
    };
    match resolve_from_catalog(catalogs.catalogs, &wanted, anchor) {
        CatalogResolutionResult::Found(found) => Some(found.resolution.specifier),
        CatalogResolutionResult::Misconfiguration(_) | CatalogResolutionResult::Unused => None,
    }
}
