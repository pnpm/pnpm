use super::{
    AddOptions,
    AddOwned,
    manifest::{
        catalog_version_requests,
        merge_catalogs,
    },
    prepared_manifest::PickedVersion,
};
use crate::{
    ImporterUpdateSeedPolicy,
    Install,
    PolicyExcludes,
    ProjectMutation,
    UpdateSeedPolicy,
    included_direct_groups,
};
use node_semver::Version;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    PkgName,
    PkgVerPeer,
    ProjectSnapshot,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_resolving_deps_resolver::{
    UpdateDepth,
    UpdateTargets,
};
use pnpm_resolving_resolver_base::PreferredVersions;
use std::collections::{
    BTreeMap,
    BTreeSet,
    HashSet,
};

/// Scoped to this project's importer: a sibling that declares the same package
/// keeps its pin, so its resolution stands.
pub(super) fn project_seed_policy(
    config: &Config,
    manifest: &PackageManifest,
    dropped_pins: HashSet<String>,
) -> BTreeMap<String, ImporterUpdateSeedPolicy> {
    if dropped_pins.is_empty() {
        return BTreeMap::new();
    }
    let manifest_dir = manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir");
    BTreeMap::from([(
        pnpm_workspace::importer_id_from_root_dir(
            config.lockfile_dir_for(manifest_dir),
            manifest_dir,
        ),
        ImporterUpdateSeedPolicy::DropOnly(unversioned_targets(dropped_pins)),
    )])
}
/// The catalogs the install resolves against when the add changed any,
/// and none when the workspace manifest already says it all.
pub(super) fn merged_catalogs_override(
    mut catalogs: Catalogs,
    updated_catalogs: &Catalogs,
) -> Option<Catalogs> {
    if updated_catalogs.is_empty() {
        return None;
    }
    merge_catalogs(&mut catalogs, updated_catalogs);
    Some(catalogs)
}
/// Scoped per importer: a project that wasn't selected keeps its pins, so its
/// resolutions stand even when it declares the same package directly.
pub(super) fn selected_add_seed(
    add: AddOptions<'_>,
    owned: &AddOwned,
    manifest: &PackageManifest,
    selected: (&[pnpm_workspace::Project], &[usize]),
    preparation: super::prepared_manifest::SelectedAddPreparation,
) -> (AddSeed, std::path::PathBuf) {
    let (projects, selected_indices) = selected;
    let manifest_dir = manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir");
    let importer_root = add.config.lockfile_dir_for(manifest_dir);
    let mut seed = AddSeed {
        requested_direct_dependencies: selected_requests(
            selected,
            importer_root,
            &preparation.requested_aliases,
        ),
        catalogs_override: preparation.catalogs_override(),
        tool_resolver: preparation.tool_resolver,
        ..Default::default()
    };
    for (&index, picked) in selected_indices.iter().zip(&preparation.picked_versions) {
        let (mut names, mut preferred) = catalog_version_requests(
            add.package_names,
            &projects[index].manifest,
            &preparation.catalogs,
            add.lockfile.document,
            add.config,
            owned.save_catalog_name.as_deref(),
        );
        seed_picked_versions(
            picked,
            &LockedVersions::of(add.lockfile.document, add.config, &projects[index].root_dir),
            (&mut names, &mut preferred),
        );
        if !names.is_empty() {
            seed.seed_policies.insert(
                pnpm_workspace::importer_id_from_root_dir(importer_root, &projects[index].root_dir),
                ImporterUpdateSeedPolicy::DropOnly(unversioned_targets(names)),
            );
        }
        seed.extend_preferences(preferred);
    }
    (seed, preparation.workspace_dir)
}
/// The seed of the install a single-project add runs, and the workspace
/// directory the add wrote its catalogs to.
pub(super) fn single_add_seed(
    add: AddOptions<'_>,
    owned: &AddOwned,
    manifest: &PackageManifest,
    preparation: super::manifest::SingleAddPreparation,
) -> (AddSeed, std::path::PathBuf) {
    let (mut dropped_pins, mut preferred_versions_override) = catalog_version_requests(
        add.package_names,
        manifest,
        &preparation.catalog_ctx.catalogs,
        add.lockfile.document,
        add.config,
        owned.save_catalog_name.as_deref(),
    );
    let manifest_dir = manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir");
    seed_picked_versions(
        &preparation.prepared.picked_versions,
        &LockedVersions::of(add.lockfile.document, add.config, manifest_dir),
        (&mut dropped_pins, &mut preferred_versions_override),
    );
    let seed = AddSeed {
        requested_direct_dependencies: BTreeMap::from([(
            pnpm_workspace::importer_id_from_root_dir(
                add.config.lockfile_dir_for(manifest_dir),
                manifest_dir,
            ),
            preparation.prepared.requested_aliases,
        )]),
        seed_policies: project_seed_policy(add.config, manifest, dropped_pins),
        preferred_versions_override,
        catalogs_override: merged_catalogs_override(
            preparation.catalog_ctx.catalogs,
            &preparation.prepared.updated_catalogs,
        ),
        workspace: preparation.workspace,
        tool_resolver: preparation.tool_resolver,
    };
    (seed, preparation.catalog_ctx.workspace_dir)
}
/// Prefer the version an explicit specifier picked, since the saved range can
/// admit newer ones, and withhold the pin the importer holds at another
/// version. A pick the fast lockfile update cannot move off needs no seed, so
/// the install can keep that fast path: the importer keeps its pin and its
/// specifier, or the lockfile holds no other version to retarget to.
pub(super) fn seed_picked_versions(
    picked_versions: &[PickedVersion],
    locked: &LockedVersions<'_>,
    seed: (&mut HashSet<String>, &mut PreferredVersions),
) {
    let (dropped_pins, preferred) = seed;
    for picked in picked_versions {
        let Some(lock) = locked.unsettled_pick(picked) else {
            continue;
        };
        crate::install_with_fresh_lockfile::prefer_requested_version(
            preferred,
            &picked.name,
            &picked.version,
        );
        if lock == PickLock::PinnedElsewhere {
            dropped_pins.insert(picked.alias.clone());
        }
    }
}
/// How the importer locks a pick the install has to move to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickLock {
    Unpinned,
    PinnedElsewhere,
}
/// What the wanted lockfile holds for the importer an add rewrites.
pub(super) struct LockedVersions<'l> {
    lockfile: Option<&'l Lockfile>,
    importer: Option<&'l ProjectSnapshot>,
}
impl<'l> LockedVersions<'l> {
    pub(super) fn of(
        lockfile: Option<&'l Lockfile>,
        config: &Config,
        manifest_dir: &std::path::Path,
    ) -> Self {
        let importer_id = pnpm_workspace::importer_id_from_root_dir(
            config.lockfile_dir_for(manifest_dir),
            manifest_dir,
        );
        let importer = lockfile.and_then(|lockfile| lockfile.importers.get(&importer_id));
        Self { lockfile, importer }
    }

    /// `None` when the fast lockfile update already lands on `picked`.
    fn unsettled_pick(&self, picked: &PickedVersion) -> Option<PickLock> {
        let PickedVersion { alias, name, version, specifier } = picked;
        let (Ok(alias), Ok(name), Ok(version)) =
            (alias.parse::<PkgName>(), name.parse::<PkgName>(), version.parse::<Version>())
        else {
            return None;
        };
        let direct = self.direct(&alias);
        let pinned_elsewhere = direct.is_some_and(|(locked, _)| {
            !locked.is_some_and(|locked| same_build(locked, &version))
        });
        let settled = match direct {
            Some(_) if pinned_elsewhere => false,
            Some((_, locked_specifier)) if locked_specifier == specifier => true,
            _ => self.only_version_of(&name, &version),
        };
        match (settled, pinned_elsewhere) {
            (true, _) => None,
            (false, false) => Some(PickLock::Unpinned),
            (false, true) => Some(PickLock::PinnedElsewhere),
        }
    }

    /// The version and specifier the importer locks `name` at as a direct
    /// dependency.
    fn direct(&self, name: &PkgName) -> Option<(Option<&'l Version>, &'l str)> {
        let dependency = self.importer?.direct_dependency(name)?;
        let version = dependency.version.as_regular().and_then(PkgVerPeer::version_semver);
        Some((version, dependency.specifier.as_str()))
    }

    /// The version of package `name` the importer locks for the direct
    /// dependency declared as `alias`.
    pub(super) fn version_in_use(&self, alias: &PkgName, name: &PkgName) -> Option<&'l Version> {
        let version = &self.importer?.direct_dependency(alias)?.version;
        let locked_name = version.as_alias().map_or(alias, |target| &target.name);
        if locked_name != name {
            return None;
        }
        version.registry_version()
    }

    /// [`Self::version_in_use`], when the importer locks it for `specifier`.
    pub(super) fn version_locked_for(
        &self,
        alias: &PkgName,
        name: &PkgName,
        specifier: &str,
    ) -> Option<&'l Version> {
        self.direct(alias)
            .filter(|(_, locked_specifier)| *locked_specifier == specifier)
            .and_then(|_| self.version_in_use(alias, name))
    }

    /// Whether `version` is the one version of `name` the lockfile holds, which
    /// is then what the fast path links a new direct dependency to.
    fn only_version_of(&self, name: &PkgName, version: &Version) -> bool {
        let mut versions = self.lockfile
            .and_then(|lockfile| lockfile.packages.as_ref())
            .into_iter()
            .flatten()
            .filter(|(key, _)| key.name == *name)
            .map(|(key, _)| key.suffix.version_semver())
            .peekable();
        versions.peek().is_some()
            && versions.all(|locked| locked.is_some_and(|locked| same_build(locked, version)))
    }
}
/// `Version`'s own equality ignores build metadata, which names a different
/// package here.
pub(super) fn same_build(locked: &Version, picked: &Version) -> bool {
    locked == picked && locked.build == picked.build
}
/// What the install resolves from: the importers whose catalog pins are
/// withheld, the versions the add named, and the catalogs as it rewrote
/// them.
#[derive(Default)]
pub(super) struct AddSeed {
    pub(super) requested_direct_dependencies: BTreeMap<String, BTreeSet<String>>,
    pub(super) seed_policies: BTreeMap<String, ImporterUpdateSeedPolicy>,
    pub(super) preferred_versions_override: PreferredVersions,
    pub(super) catalogs_override: Option<Catalogs>,
    /// `None` for a selected add, whose selection carries the projects.
    pub(super) workspace: Option<crate::DiscoveredWorkspace>,
    pub(super) tool_resolver: Option<crate::SharedToolResolver>,
}
impl AddSeed {
    fn extend_preferences(&mut self, preferred: PreferredVersions) {
        for (name, selectors) in preferred {
            self.preferred_versions_override
                .entry(name)
                .or_default()
                .extend(selectors);
        }
    }
}

/// `dependency_groups` names the manifest group the new
/// package is saved into ([`prepare_manifest`](crate::add::manifest::prepare_manifest)), not an
/// include filter: unless `included_groups` narrows it, and like
/// `remove`, the re-resolve walks every dependency group so the other
/// groups' entries stay in the lockfile, the virtual store, and
/// `node_modules`.
/// `None` defers to `config.prefer_frozen_lockfile`, which is
/// what lets the fast lockfile update absorb the manifest edit
/// [`prepare_manifest`](crate::add::manifest::prepare_manifest) just made. It only absorbs an addition the
/// lockfile already holds a satisfying version for; anything else
/// fails the freshness gate and reaches the resolver.
/// A `catalog:` dependency's manifest specifier doesn't change when the version
/// behind it does, so the freshness gate would hold and the install would never
/// reach the resolver. Nor would it absorb a version an explicit specifier
/// picked below one the lockfile already holds.
pub(super) fn add_install<'i>(
    add: AddOptions<'i>,
    owned: AddOwned,
    manifest: &'i PackageManifest,
    seed: AddSeed,
) -> (Install<'i, Vec<DependencyGroup>>, Option<crate::SharedToolResolver>) {
    let named_a_version = !seed.seed_policies.is_empty();
    let reresolves = named_a_version
        || !seed.preferred_versions_override.is_empty()
        || requests_peer_provider(add.lockfile.document, &seed.requested_direct_dependencies);
    let included_groups = owned.included_groups.unwrap_or_else(|| {
        included_direct_groups(add.config.optional).collect()
    });
    let mut install = Install::new(
        owned.tarball_mem_cache,
        add.resolved_packages,
        (add.http_client, owned.http_client_arc),
        add.config,
        manifest,
        add.lockfile.source,
        included_groups,
    );
    install.lockfile_policy.prefer_frozen = reresolves.then_some(false);
    install.lockfile_policy.excludes = PolicyExcludes::Persist;
    install.execution.mutation = ProjectMutation::InstallSome;
    install.execution.installs_only = false;
    install.execution.lockfile_only = add.lockfile_only;
    install.resolution.update_seed_policy = if named_a_version {
        UpdateSeedPolicy::ByImporter {
            policies: seed.seed_policies,
            max_depth: UpdateDepth::new(0),
        }
    } else {
        UpdateSeedPolicy::KeepAll
    };
    let mut overrides: crate::PreferredVersionsOverride = seed
        .preferred_versions_override
        .into();
    overrides.requested_direct_dependencies = seed.requested_direct_dependencies;
    install.resolution.preferred_versions_override = Some(overrides);
    install.context.emit_initial_manifest = false;
    install.context.lockfile_path = add.lockfile.path;
    install.projects.supported_architectures = owned.supported_architectures;
    install.projects.catalogs_override = seed.catalogs_override;
    install.projects.discovered_workspace = seed.workspace;
    (install, seed.tool_resolver)
}
/// Update targets that no selector scoped to a version line: a `catalog:`
/// re-resolution moves whatever version the catalog entry now names.
pub(super) fn unversioned_targets(names: HashSet<String>) -> UpdateTargets {
    names
        .into_iter()
        .map(|name| (name, None))
        .collect()
}

fn requests_peer_provider(
    lockfile: Option<&Lockfile>,
    requests: &BTreeMap<String, BTreeSet<String>>,
) -> bool {
    let names: HashSet<_> = requests.values().flatten().collect();
    if names.is_empty() {
        return false;
    }
    lockfile
        .and_then(|lockfile| lockfile.packages.as_ref())
        .into_iter()
        .flatten()
        .any(|(_, package)| {
            package.peer_dependencies
                .iter()
                .flatten()
                .any(|(name, _)| names.contains(name))
        })
}

fn selected_requests(
    (projects, indices): (&[pnpm_workspace::Project], &[usize]),
    importer_root: &std::path::Path,
    aliases: &[BTreeSet<String>],
) -> BTreeMap<String, BTreeSet<String>> {
    indices
        .iter()
        .zip(aliases)
        .map(|(&index, aliases)| {
            (
                pnpm_workspace::importer_id_from_root_dir(importer_root, &projects[index].root_dir),
                aliases.clone(),
            )
        })
        .collect()
}
