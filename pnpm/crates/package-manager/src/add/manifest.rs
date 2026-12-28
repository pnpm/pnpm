use super::{
    AddError,
    AddOptions,
    AddOwned,
    AddResolution,
    AddResolveInputs,
    prepared_manifest::{
        PickedVersion,
        PreparedManifest,
    },
    specifier::resolve_added_dependency,
    workspace_specifier::workspace_projects_for_add,
};
use crate::{
    CatalogDecision,
    DIRECT_GROUPS,
    DiscoveredWorkspace,
    catalog_cleanup::{
        write_workspace_catalogs,
        write_workspace_catalogs_selected,
    },
    emit_initial_package_manifest,
    install::WorkspaceManifestRollbackGuard,
};
use futures_util::{
    StreamExt,
    stream::FuturesOrdered,
};
use pnpm_catalogs_config::get_catalogs_from_workspace_manifest;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::{
    Config,
    SaveWorkspaceProtocol,
};
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::Reporter;
use pnpm_resolving_resolver_base::PreferredVersions;
use std::{
    collections::{
        BTreeSet,
        HashSet,
    },
    path::PathBuf,
    sync::Arc,
};

pub(super) async fn prepare_selected_add<Reporter: self::Reporter>(
    projects: &mut [pnpm_workspace::Project],
    indices: &[usize],
    add: AddOptions<'_>,
    owned: &AddOwned,
) -> Result<(SelectedAddPreparation, Option<WorkspaceManifestRollbackGuard>), AddError> {
    let prepared = prepare_selected_manifests::<Reporter>(projects, indices, add, owned).await?;
    let dir = &prepared.workspace_dir;
    let snapshot = add.config.catalog_prune
        .then(|| WorkspaceManifestRollbackGuard::snapshot(dir, &prepared.updated_catalogs))
        .transpose()
        .map_err(AddError::WriteWorkspaceManifest)?;
    write_workspace_catalogs_selected(add.config, dir, &prepared.updated_catalogs, None, projects)
        .map_err(AddError::WriteWorkspaceManifest)?;
    Ok((prepared, snapshot.and_then(WorkspaceManifestRollbackGuard::new)))
}

pub(super) async fn prepare_single_add<Reporter: self::Reporter>(
    add: AddOptions<'_>,
    owned: &AddOwned,
    manifest: &mut PackageManifest,
) -> Result<(SingleAddPreparation, Option<WorkspaceManifestRollbackGuard>), AddError> {
    let resolution = AddResolution::new(add.config);
    let catalog_ctx = read_catalog_ctx(manifest, add.config)?;
    let mut workspace_projects =
        walk_workspace_for_add(add, owned, &catalog_ctx.catalogs, manifest);
    let workspace_packages =
        crate::install::build_workspace_packages_map(workspace_projects.as_deref());
    let git_source_cache = Arc::new(pnpm_git_fetcher::GitSourceCache::default());
    let prepared = prepare_manifest::<Reporter>(
        manifest,
        &AddResolveInputs {
            add,
            owned,
            git_source_cache: &git_source_cache,
            resolution: &resolution,
            preferred_versions: &std::sync::OnceLock::new(),
            catalogs: &catalog_ctx.catalogs,
            prefix: &catalog_ctx.prefix,
            workspace_packages: workspace_packages.as_ref(),
        },
        owned.dependency_groups.as_deref(),
    )
    .await?;
    if let Some(projects) = &mut workspace_projects {
        crate::install::replace_project_manifest(projects, manifest);
    }
    let workspace = workspace_projects.map(DiscoveredWorkspace::new);
    let preparation = SingleAddPreparation {
        catalog_ctx,
        prepared,
        workspace,
        tool_resolver: resolution.into_tool_resolver(),
    };
    let guard = preparation.write_catalogs(add.config, manifest)?;
    Ok((preparation, guard))
}
/// The workspace projects, walked only when resolving the selectors reads them.
fn walk_workspace_for_add(
    add: AddOptions<'_>,
    owned: &AddOwned,
    catalogs: &Catalogs,
    manifest: &PackageManifest,
) -> Option<Vec<pnpm_workspace::Project>> {
    (add.config.link_workspace_packages.enabled_at_depth(0)
        || add.config.save_workspace_protocol != SaveWorkspaceProtocol::Rolling
        || super::range_fallback::needs_workspace_range_fallback(
            add,
            owned.save_catalog_name.as_deref(),
            catalogs,
            manifest,
        ))
    .then(|| workspace_projects_for_add(add.config, manifest))
    .flatten()
}

pub(super) fn catalog_version_requests(
    package_selectors: &[String],
    manifest: &PackageManifest,
    catalogs: &Catalogs,
    lockfile: Option<&Lockfile>,
    config: &Config,
    save_catalog_name: Option<&str>,
) -> (HashSet<String>, PreferredVersions) {
    let mut names = HashSet::new();
    let mut preferred = PreferredVersions::new();
    if config.catalog_mode == pnpm_config::CatalogMode::Manual && save_catalog_name.is_none() {
        return (names, preferred);
    }
    for selector in package_selectors {
        let Some((alias, wanted)) =
            catalog_version_request(selector, manifest, catalogs, lockfile, save_catalog_name)
        else {
            continue;
        };
        crate::install_with_fresh_lockfile::prefer_requested_version(
            &mut preferred,
            &alias,
            &wanted,
        );
        names.insert(alias);
    }
    (names, preferred)
}
/// The `(alias, version)` an add selector asks a catalog to move to, or `None`
/// when the catalog already covers it or the selector names no exact version.
pub(super) fn catalog_version_request(
    selector: &str,
    manifest: &PackageManifest,
    catalogs: &Catalogs,
    lockfile: Option<&Lockfile>,
    save_catalog_name: Option<&str>,
) -> Option<(String, String)> {
    let parsed = pnpm_resolving_parse_wanted_dependency::parse_wanted_dependency(selector);
    let (Some(alias), Some(wanted)) = (parsed.alias, parsed.bare_specifier) else {
        return None;
    };
    node_semver::Version::parse(&wanted).ok()?;
    let previous = manifest
        .dependencies(DIRECT_GROUPS)
        .find_map(|(name, specifier)| (name == alias).then_some(specifier));
    let catalog_name = crate::per_dep_catalog_name(previous, save_catalog_name);
    let entry = catalogs
        .get(catalog_name)
        .and_then(|catalog| catalog.get(&alias))?;
    if !crate::catalog_covers(entry, &wanted) {
        return None;
    }
    let resolved = lockfile
        .and_then(|lockfile| lockfile.catalogs.as_ref())
        .and_then(|catalogs| catalogs.get(catalog_name))
        .and_then(|catalog| catalog.get(&alias))
        .map(|entry| entry.version.as_str());
    if resolved == Some(wanted.as_str()) {
        return None;
    }
    Some((alias, wanted))
}
pub(super) struct SingleAddPreparation {
    pub(super) catalog_ctx: AddCatalogCtx,
    pub(super) prepared: PreparedManifest,
    /// The workspace projects the add walked, with the manifest it
    /// rewrote, for the install to read instead of walking them again.
    pub(super) workspace: Option<DiscoveredWorkspace>,
    pub(super) tool_resolver: Option<crate::SharedToolResolver>,
}

impl SingleAddPreparation {
    fn write_catalogs(
        &self,
        config: &Config,
        manifest: &PackageManifest,
    ) -> Result<Option<WorkspaceManifestRollbackGuard>, AddError> {
        let dir = &self.catalog_ctx.workspace_dir;
        let entries = &self.prepared.updated_catalogs;
        let snapshot = config.catalog_prune
            .then(|| WorkspaceManifestRollbackGuard::snapshot(dir, entries))
            .transpose()
            .map_err(AddError::WriteWorkspaceManifest)?;
        write_workspace_catalogs(config, Some(dir), entries, None, manifest)
            .map_err(AddError::WriteWorkspaceManifest)?;
        Ok(snapshot.and_then(WorkspaceManifestRollbackGuard::new))
    }
}

pub(super) struct AddCatalogCtx {
    pub(super) catalogs: Catalogs,
    pub(super) workspace_dir: PathBuf,
    pub(super) prefix: String,
}
pub(super) struct SelectedAddPreparation {
    pub(super) catalogs: Catalogs,
    pub(super) updated_catalogs: Catalogs,
    /// One list per selected project, in selection order.
    pub(super) picked_versions: Vec<Vec<PickedVersion>>,
    pub(super) requested_aliases: Vec<BTreeSet<String>>,
    pub(super) catalogs_override: Option<Catalogs>,
    pub(super) workspace_dir: PathBuf,
    pub(super) tool_resolver: Option<crate::SharedToolResolver>,
}
pub(super) async fn prepare_selected_manifests<Reporter: self::Reporter>(
    projects: &mut [pnpm_workspace::Project],
    selected_indices: &[usize],
    add: AddOptions<'_>,
    owned: &AddOwned,
) -> Result<SelectedAddPreparation, AddError> {
    let first_index = *selected_indices.first().expect("selected add requires a project");
    let catalog_ctx = read_catalog_ctx(&projects[first_index].manifest, add.config)?;
    let mut catalogs = catalog_ctx.catalogs;
    let mut updated_catalogs = Catalogs::new();
    let mut picked_versions = Vec::with_capacity(selected_indices.len());
    let mut requested_aliases = Vec::with_capacity(selected_indices.len());
    // One resolution across every selected
    // project: the picker is created on first use (a selection that resolves
    // no `latest` tag never builds one), and the shared caches keep the same
    // package from being fetched once per project.
    let resolution = AddResolution::new(add.config);
    // Indexed once, before the loop mutates any manifest: a
    // `workspace:` request saved into project A resolves against the
    // versions the projects declared on entry, not against a sibling
    // that this same command already rewrote.
    let workspace_packages = crate::install::build_workspace_packages_map(Some(projects));
    let git_source_cache = Arc::new(pnpm_git_fetcher::GitSourceCache::default());

    for &index in selected_indices {
        let prepared = prepare_manifest::<Reporter>(
            &mut projects[index].manifest,
            &AddResolveInputs {
                add,
                owned,
                git_source_cache: &git_source_cache,
                resolution: &resolution,
                preferred_versions: &std::sync::OnceLock::new(),
                catalogs: &catalogs,
                prefix: &catalog_ctx.prefix,
                workspace_packages: workspace_packages.as_ref(),
            },
            owned.dependency_groups.as_deref(),
        )
        .await?;
        merge_catalogs(&mut catalogs, &prepared.updated_catalogs);
        merge_catalogs(&mut updated_catalogs, &prepared.updated_catalogs);
        picked_versions.push(prepared.picked_versions);
        requested_aliases.push(prepared.requested_aliases);
    }

    let catalogs_override = (!updated_catalogs.is_empty()).then_some(catalogs.clone());
    Ok(SelectedAddPreparation {
        catalogs,
        updated_catalogs,
        picked_versions,
        requested_aliases,
        catalogs_override,
        workspace_dir: catalog_ctx.workspace_dir,
        tool_resolver: resolution.into_tool_resolver(),
    })
}
/// The manifest group `name` already occupies, in pnpm's
/// `guessDependencyType` scan order.
pub(super) fn guess_dependency_group(
    manifest: &PackageManifest,
    name: &str,
) -> Option<DependencyGroup> {
    [DependencyGroup::Optional, DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Peer]
        .into_iter()
        .find(|&group| {
            manifest
                .dependencies([group])
                .any(|(dep, _)| dep == name)
        })
}
/// Resolve every selector against `catalogs` concurrently, then apply them
/// to `manifest`.
///
/// Every selector is resolved before the manifest is touched so the
/// `initial` manifest event still reports the pre-add shape exactly once,
/// however many selectors a single `add` carries. `FuturesOrdered` overlaps
/// the registry requests while keeping the buffered catalog warnings and the
/// applied dependencies in selector order. The resolution state is
/// threaded in so one selected-add pass shares it across every project it
/// touches.
pub(super) async fn prepare_manifest<Reporter: self::Reporter>(
    manifest: &mut PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
    dependency_groups: Option<&[DependencyGroup]>,
) -> Result<PreparedManifest, AddError> {
    let resolved_dependencies = resolve_dependencies::<Reporter>(
        manifest,
        inputs,
        inputs.add.package_names.iter().map(String::as_str),
    )
    .await?;
    let types_dependencies =
        resolve_types_dependencies::<Reporter>(manifest, inputs, &resolved_dependencies).await?;

    emit_initial_package_manifest::<Reporter>(manifest);

    for dependency in &resolved_dependencies {
        save_dependency(manifest, dependency, dependency_groups)?;
    }

    for dependency in &types_dependencies {
        manifest
            .add_dependency(
                &dependency.package_name,
                &dependency.manifest_specifier,
                DependencyGroup::Dev,
            )
            .map_err(AddError::AddDependencyToManifest)?;
    }
    Ok(PreparedManifest::collect(resolved_dependencies.into_iter().chain(types_dependencies)))
}
/// Write `dependency` into its groups of `manifest`, with the
/// `dependenciesMeta.<name>.tool` flag set exactly when it is a tool.
fn save_dependency(
    manifest: &mut PackageManifest,
    dependency: &super::specifier::ResolvedAddedDependency,
    dependency_groups: Option<&[DependencyGroup]>,
) -> Result<(), AddError> {
    let name = &dependency.package_name;
    let groups = if dependency.is_tool {
        super::tool::tool_dependency_groups(dependency_groups, name)?
    } else {
        target_dependency_groups(dependency_groups, manifest, name)
    };
    for dependency_group in groups {
        manifest
            .add_dependency(name, &dependency.manifest_specifier, dependency_group)
            .map_err(AddError::AddDependencyToManifest)?;
    }
    if dependency.is_tool {
        manifest.mark_tool(name).map_err(AddError::AddDependencyToManifest)?;
    } else {
        manifest.unmark_tool(name);
    }
    Ok(())
}

async fn resolve_dependencies<'s, Reporter: self::Reporter>(
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
    selectors: impl IntoIterator<Item = &'s str>,
) -> Result<Vec<super::specifier::ResolvedAddedDependency>, AddError> {
    let mut resolution_futures = FuturesOrdered::new();
    for package_selector in selectors {
        resolution_futures.push_back(resolve_added_dependency(package_selector, manifest, inputs));
    }
    let mut dependencies = Vec::with_capacity(resolution_futures.len());
    while let Some(result) = resolution_futures.next().await {
        let dependency = result?;
        for warning in &dependency.warnings {
            Reporter::emit(warning);
        }
        dependencies.push(dependency);
    }
    Ok(dependencies)
}

async fn resolve_types_dependencies<Reporter: self::Reporter>(
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
    dependencies: &[super::specifier::ResolvedAddedDependency],
) -> Result<Vec<super::specifier::ResolvedAddedDependency>, AddError> {
    if !inputs.add.save_types {
        return Ok(Vec::new());
    }
    let mut names: HashSet<&str> = dependencies
        .iter()
        .map(|dependency| dependency.package_name.as_str())
        .collect();
    let selectors = dependencies
        .iter()
        .filter_map(|dependency| dependency.types_selector.as_deref())
        .filter(|selector| names.insert(super::specifier::split_name_spec(selector).0));
    resolve_dependencies::<Reporter>(manifest, inputs, selectors).await
}

/// The manifest groups an added dependency is written to. With none requested
/// this is pnpm's `guessDependencyType`: keep an already-declared package in
/// its group; a peer-only entry stays untouched (the install still resolves
/// it); a new package lands in `dependencies`.
pub(super) fn target_dependency_groups(
    dependency_groups: Option<&[DependencyGroup]>,
    manifest: &PackageManifest,
    package_name: &str,
) -> Vec<DependencyGroup> {
    if let Some(groups) = dependency_groups {
        return groups.to_vec();
    }
    match guess_dependency_group(manifest, package_name) {
        Some(DependencyGroup::Peer) => Vec::new(),
        Some(group) => vec![group],
        None => vec![DependencyGroup::Prod],
    }
}
pub(super) fn read_catalog_ctx(
    manifest: &PackageManifest,
    config: &Config,
) -> Result<AddCatalogCtx, AddError> {
    let manifest_dir = manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir")
        .to_path_buf();
    let workspace_dir_opt =
        crate::install::configured_or_discovered_workspace_dir(config, &manifest_dir)
            .map_err(AddError::FindWorkspaceDir)?;
    let catalogs = if let Some(catalogs) = config.catalogs.clone() {
        catalogs
    } else {
        let workspace_manifest = match workspace_dir_opt.as_deref() {
            Some(dir) => pnpm_workspace::read_workspace_manifest(dir)
                .map_err(AddError::ReadWorkspaceManifest)?,
            None => None,
        };
        get_catalogs_from_workspace_manifest(workspace_manifest.as_ref())
            .map_err(AddError::InvalidCatalogsConfiguration)?
    };
    let workspace_dir = workspace_dir_opt.unwrap_or(manifest_dir);
    let prefix = workspace_dir.to_string_lossy().into_owned();
    Ok(AddCatalogCtx { catalogs, workspace_dir, prefix })
}
pub(super) fn merge_catalogs(target: &mut Catalogs, updates: &Catalogs) {
    for (catalog_name, entries) in updates {
        let catalog = target.entry(catalog_name.clone()).or_default();
        for (dependency, specifier) in entries {
            catalog.insert(dependency.clone(), specifier.clone());
        }
    }
}
/// Write an added dependency's catalog entry when the decision moves it into a
/// catalog, and hand back the specifier the manifest records.
pub(super) fn apply_catalog_decision(
    decision: CatalogDecision,
    package_name: &str,
    bare_specifier: String,
    updated_catalogs: &mut Catalogs,
) -> String {
    match decision {
        CatalogDecision::KeepDirect => bare_specifier,
        CatalogDecision::Catalog { manifest_specifier, updated_entry } => {
            if let Some(entry) = updated_entry {
                updated_catalogs
                    .entry(entry.catalog_name)
                    .or_default()
                    .insert(package_name.to_string(), entry.specifier);
            }
            manifest_specifier
        }
    }
}
