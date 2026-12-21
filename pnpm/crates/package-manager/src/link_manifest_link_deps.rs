use crate::{
    SymlinkPackageError,
    safe_join_modules_dir::{
        InvalidDependencyAliasError,
        safe_join_modules_dir,
    },
    symlink_package,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_cmd_shim::LinkBinsOptions;
use pnpm_deps_restorer::ImporterModulesDirs;
use pnpm_lockfile::ProjectSnapshot;
use pnpm_modules_yaml::IncludedDependencies;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::{
    AddedRoot,
    DependencyType,
    LogEvent,
    LogLevel,
    RootLog,
    RootMessage,
};
use pnpm_resolving_resolver_base::{
    WorkspacePackage,
    WorkspacePackages,
};
use std::{
    borrow::Cow,
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// Symlink direct dependencies omitted from the lockfile importer because
/// `excludeLinksFromLockfile` is enabled. Importer-owned aliases are left to
/// the lockfile materialization passes so their dedupe decisions are preserved.
pub(crate) fn link_manifest_link_deps<Reporter: pnpm_reporter::Reporter>(
    modules_dirs: &ImporterModulesDirs,
    project_manifests: &[(PathBuf, &PackageManifest)],
    importers: Option<&HashMap<String, ProjectSnapshot>>,
    workspace_links: Option<WorkspaceLinks<'_>>,
    included: IncludedDependencies,
    link_options: &LinkBinsOptions,
) -> Result<(), LinkManifestLinkDepsError> {
    for (project_dir, manifest) in project_manifests {
        let importer_snapshot = importers.and_then(|importers| {
            importers.get(&pnpm_workspace::importer_id_from_root_dir(
                modules_dirs.lockfile_dir(),
                project_dir,
            ))
        });
        let project = ProjectLinks {
            project_dir,
            modules_dir: modules_dirs.of(project_dir),
            real_modules_dir: std::cell::OnceCell::new(),
            importer_snapshot,
            workspace_links,
            included,
            link_options,
        };
        link_project_manifest_deps::<Reporter>(&project, manifest)?;
    }
    Ok(())
}

pub(crate) struct PruneManifestLinkDeps<'a> {
    pub(crate) modules_dirs: &'a ImporterModulesDirs,
    pub(crate) project_manifests: &'a [(PathBuf, &'a PackageManifest)],
    pub(crate) importers: Option<&'a HashMap<String, ProjectSnapshot>>,
    pub(crate) workspace_links: Option<WorkspaceLinks<'a>>,
    pub(crate) previously_included: IncludedDependencies,
    pub(crate) new_included: IncludedDependencies,
    pub(crate) prunable_importer_ids: Option<&'a HashSet<String>>,
}

pub(crate) fn prune_manifest_link_deps(
    options: &PruneManifestLinkDeps<'_>,
) -> Result<(), pnpm_deps_restorer::PruneDirectDepsError> {
    let old_groups = pnpm_deps_restorer::selected_groups(options.previously_included);
    let new_groups = pnpm_deps_restorer::selected_groups(options.new_included);
    for (project_dir, manifest) in options.project_manifests {
        let importer_id = pnpm_workspace::importer_id_from_root_dir(
            options.modules_dirs.lockfile_dir(),
            project_dir,
        );
        if options.prunable_importer_ids.is_some_and(|ids| !ids.contains(&importer_id)) {
            continue;
        }
        let importer_snapshot = options.importers.and_then(|importers| importers.get(&importer_id));
        prune_project_manifest_link_deps(
            options,
            project_dir,
            manifest,
            importer_snapshot,
            &old_groups,
            &new_groups,
        )?;
    }
    Ok(())
}

fn prune_project_manifest_link_deps(
    options: &PruneManifestLinkDeps<'_>,
    project_dir: &Path,
    manifest: &PackageManifest,
    importer_snapshot: Option<&ProjectSnapshot>,
    old_groups: &[DependencyGroup],
    new_groups: &[DependencyGroup],
) -> Result<(), pnpm_deps_restorer::PruneDirectDepsError> {
    let new_names: HashSet<&str> = manifest
        .dependencies(new_groups.iter().copied())
        .map(|(alias, _)| alias)
        .collect();
    let Some(modules_dir) = options.modules_dirs.confined(&options.modules_dirs.of(project_dir))
    else {
        return Ok(());
    };
    for (alias, spec) in manifest.dependencies(old_groups.iter().copied()) {
        if new_names.contains(alias) {
            continue;
        }
        if let Some(snapshot) = importer_snapshot
            && (snapshot_has_alias(snapshot, alias)
                || manifest_link(project_dir, options.workspace_links, alias, spec).is_none())
        {
            continue;
        }
        pnpm_deps_restorer::remove_direct_dep_link(&modules_dir, alias)?;
    }
    Ok(())
}

/// One project's lockfile-excluded linked dependencies and where they are placed.
struct ProjectLinks<'a> {
    project_dir: &'a Path,
    modules_dir: PathBuf,
    real_modules_dir: std::cell::OnceCell<PathBuf>,
    importer_snapshot: Option<&'a ProjectSnapshot>,
    workspace_links: Option<WorkspaceLinks<'a>>,
    included: IncludedDependencies,
    link_options: &'a LinkBinsOptions,
}

impl ProjectLinks<'_> {
    /// Where links are written. Looked up on the first link, so a project
    /// without one costs no filesystem call.
    fn real_modules_dir(&self) -> &Path {
        self.real_modules_dir.get_or_init(|| {
            pnpm_fs::symlinked_dir_real_path(self.project_dir, &self.modules_dir)
                .unwrap_or_else(|| self.modules_dir.clone())
        })
    }
}

fn link_project_manifest_deps<Reporter: pnpm_reporter::Reporter>(
    project: &ProjectLinks<'_>,
    manifest: &PackageManifest,
) -> Result<(), LinkManifestLinkDepsError> {
    // Aliases this pass placed (created or already-correct), for
    // the bin-linking sweep below.
    let mut linked_aliases: Vec<String> = Vec::new();
    // Per-group iteration (instead of one flattened
    // `manifest.dependencies([...])` pass) so the `pnpm:root added`
    // event below carries the dependency's real group.
    for (included, group) in [
        (project.included.dependencies, DependencyGroup::Prod),
        (project.included.dev_dependencies, DependencyGroup::Dev),
        (project.included.includes_project_optional_dependencies(), DependencyGroup::Optional),
    ] {
        if !included {
            continue;
        }
        for (alias, spec) in manifest.dependencies([group]) {
            if link_manifest_dep::<Reporter>(project, group, alias, spec)? {
                // Bins are (re-)linked for reused symlinks too, the
                // `.bin` entry may be missing even when the package
                // link itself is already correct.
                linked_aliases.push(alias.to_string());
            }
        }
    }
    // Link the placed deps' declared bins into
    // `<modules_dir>/.bin`, matching v11's `linkDirectDeps` which
    // bin-linked every direct dep including `link:` ones. The
    // helper reads each manifest through the symlink and skips
    // targets without a `package.json` (Bit's manifest-less
    // component links), so a bin-less link is a no-op.
    if !linked_aliases.is_empty() {
        crate::link_bins_dir(
            project.real_modules_dir(),
            crate::BinCandidates::Aliases(&linked_aliases),
            crate::BinsDirPass::new(project.link_options),
        )
        .map_err(LinkManifestLinkDepsError::LinkBins)?;
    }
    Ok(())
}

/// Place one manifest-linked dependency, answering whether it now owns a slot
/// in the project's `node_modules`.
fn link_manifest_dep<Reporter: pnpm_reporter::Reporter>(
    project: &ProjectLinks<'_>,
    group: DependencyGroup,
    alias: &str,
    spec: &str,
) -> Result<bool, LinkManifestLinkDepsError> {
    if project.importer_snapshot.is_some_and(|snapshot| snapshot_has_alias(snapshot, alias)) {
        return Ok(false);
    }
    let Some(target_path) =
        manifest_link_target(project.project_dir, project.workspace_links, alias, spec)
    else {
        return Ok(false);
    };
    // The alias is a raw `package.json` object key, an
    // unvalidated string. Route the join through the same
    // package-name validity check the lockfile-driven
    // passes apply, so a crafted alias (`../.git`, an
    // absolute path, a backslash) cannot escape
    // `node_modules/`.
    let symlink_path = safe_join_modules_dir(project.real_modules_dir(), alias)
        .map_err(LinkManifestLinkDepsError::InvalidAlias)?;
    let outcome = symlink_package(&target_path, &symlink_path)
        .map_err(|source| LinkManifestLinkDepsError::Symlink {
            alias: alias.to_string(),
            source,
        })?;
    if !outcome.reused {
        // `pnpm:root added`: mirror the lockfile-driven pass's
        // per-dependency emit so manifest-linked deps show up
        // in the `+N` summary and NDJSON output like
        // pnpm v11's `linkDirectDeps` reported them.
        Reporter::emit(&LogEvent::Root(RootLog {
            level: LogLevel::Debug,
            message: RootMessage::Added {
                prefix: project.project_dir.display().to_string(),
                added: AddedRoot {
                    name: alias.to_string(),
                    real_name: alias.to_string(),
                    // The target travels in `linked_from`, so the
                    // summary renders `<- <path>` and an embedder's
                    // `hideLinkedPkgsDiff` matches it.
                    version: None,
                    dependency_type: Some(dependency_type_of(group)),
                    id: None,
                    latest: None,
                    linked_from: Some(target_path.display().to_string()),
                    registry_package: None,
                },
            },
        }));
    }
    Ok(true)
}

fn manifest_link_target(
    project_dir: &Path,
    workspace_links: Option<WorkspaceLinks<'_>>,
    alias: &str,
    spec: &str,
) -> Option<PathBuf> {
    match manifest_link(project_dir, workspace_links, alias, spec)? {
        ManifestLink::Local(dir) => Some(dir),
        ManifestLink::Workspace(package) => unique_workspace_package_dir(package),
    }
}

/// What a manifest dependency left out of the lockfile links to.
enum ManifestLink<'a> {
    /// A `link:` spec's directory.
    Local(PathBuf),
    /// The workspace project the spec picks, which may have
    /// [`duplicates`](pnpm_resolving_resolver_base::WorkspacePackage::duplicates).
    Workspace(&'a WorkspacePackage),
}

fn manifest_link<'a>(
    project_dir: &Path,
    workspace_links: Option<WorkspaceLinks<'a>>,
    alias: &str,
    spec: &str,
) -> Option<ManifestLink<'a>> {
    let resolved = match workspace_links {
        Some(links) => links.resolve_specifier(
            alias,
            spec,
            CatalogAnchor::Reanchor {
                workspace_dir: links.workspace_dir,
                consumer_dir: Some(project_dir),
            },
        )?,
        None => Cow::Borrowed(spec),
    };
    if resolved.starts_with("link:") {
        let dir = pnpm_resolving_local_resolver::local_spec_path(&resolved, project_dir);
        return Some(ManifestLink::Local(dir));
    }
    workspace_link_package(workspace_links?.packages?, alias, &resolved)
        .map(ManifestLink::Workspace)
}

/// What a manifest dependency is matched against to find the workspace
/// package that `excludeLinksFromLockfile` left its link to out of the
/// lockfile.
#[derive(Clone, Copy)]
pub struct WorkspaceLinks<'a> {
    pub packages: Option<&'a WorkspacePackages>,
    pub workspace_dir: &'a Path,
    /// Dereferences a `catalog:` spec before matching, as resolution does.
    pub catalogs: &'a Catalogs,
}

/// The directory `spec` links to, or `None` when no single workspace project
/// answers to it, including when the picked name and version have
/// [`duplicates`](pnpm_resolving_resolver_base::WorkspacePackage::duplicates).
pub(crate) fn workspace_link_target(
    packages: &WorkspacePackages,
    alias: &str,
    spec: &str,
) -> Option<PathBuf> {
    unique_workspace_package_dir(workspace_link_package(packages, alias, spec)?)
}

fn unique_workspace_package_dir(package: &WorkspacePackage) -> Option<PathBuf> {
    package.duplicates
        .is_empty()
        .then(|| {
            pnpm_resolving_npm_resolver::resolve_workspace_package_dir(
                &package.root_dir,
                &package.manifest,
            )
        })
}

/// The workspace project a registry-style `spec` picks, duplicates or not.
fn workspace_link_package<'a>(
    packages: &'a WorkspacePackages,
    alias: &str,
    spec: &str,
) -> Option<&'a WorkspacePackage> {
    let parsed = pnpm_resolving_npm_resolver::parse_bare_specifier(
        spec,
        Some(alias),
        "latest",
        "https://registry.npmjs.org/",
    )?;
    if parsed.revision.is_some() {
        return None;
    }
    let versions = packages.get(&parsed.name)?;
    let version =
        pnpm_resolving_npm_resolver::pick_matching_local_version_or_null(versions, &parsed)?;
    versions.get(&version)
}

impl WorkspaceLinks<'_> {
    /// `None` for a `catalog:` spec whose catalog has no usable entry.
    #[cfg_attr(
        dylint_lib = "perfectionist",
        expect(
            perfectionist::needless_borrowed_parameters,
            reason = "the alias is copied only for a catalog: spec, and the caller borrows it"
        )
    )]
    pub(crate) fn resolve_specifier<'spec>(
        self,
        alias: &str,
        spec: &'spec str,
        anchor: CatalogAnchor<'_>,
    ) -> Option<Cow<'spec, str>> {
        if !spec.starts_with("catalog:") {
            return Some(Cow::Borrowed(spec));
        }
        let wanted =
            WantedDependency { alias: alias.to_string(), bare_specifier: spec.to_string() };
        match resolve_from_catalog(self.catalogs, &wanted, anchor) {
            CatalogResolutionResult::Found(found) => Some(Cow::Owned(found.resolution.specifier)),
            CatalogResolutionResult::Unused => Some(Cow::Borrowed(spec)),
            CatalogResolutionResult::Misconfiguration(_) => None,
        }
    }
}

fn dependency_type_of(group: DependencyGroup) -> DependencyType {
    match group {
        DependencyGroup::Prod => DependencyType::Prod,
        DependencyGroup::Dev => DependencyType::Dev,
        DependencyGroup::Optional => DependencyType::Optional,
        // The group list this pass iterates is peer-free.
        DependencyGroup::Peer => unreachable!("peers are not iterated by this pass"),
    }
}

/// `true` when the importer snapshot resolves `alias` in any of the
/// non-peer dependency groups, i.e. the lockfile knows the dep and
/// the lockfile-driven passes own its materialization.
pub(crate) fn snapshot_has_alias(snapshot: &ProjectSnapshot, alias: &str) -> bool {
    [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional]
        .into_iter()
        .filter_map(|group| snapshot.get_map_by_group(group))
        .any(|deps| {
            deps.keys()
                .any(|name| name.to_string() == alias)
        })
}

/// Error type of the pass that links dependencies `excludeLinksFromLockfile` keeps out of the lockfile.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum LinkManifestLinkDepsError {
    /// A dependency key that is not a valid npm package name; it
    /// would escape `node_modules/` (or collide with pnpm's layout)
    /// when joined as a directory name.
    #[diagnostic(transparent)]
    InvalidAlias(#[error(source)] InvalidDependencyAliasError),

    /// Creating one manifest-linked dependency's symlink failed.
    #[display("Failed to link manifest-linked dependency {alias:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_LINK_MANIFEST_LINK_DEP_FAILED))]
    Symlink {
        alias: String,
        #[error(source)]
        source: SymlinkPackageError,
    },

    /// Linking the placed deps' bins into `<modules_dir>/.bin` failed.
    #[diagnostic(transparent)]
    LinkBins(#[error(source)] pnpm_cmd_shim::LinkBinsError),
}

#[cfg(test)]
mod tests;
