//! Reconcile an existing `node_modules` with the wanted lockfile before
//! linking: remove direct-dependency links (and their bin shims) the
//! wanted lockfile no longer records (or, under `dedupeDirectDeps`, that
//! the workspace root now provides), unlink hoisted aliases absent
//! from the wanted hoist plan, and emit the `pnpm:root` `removed` and
//! `pnpm:stats` `removed` events. Runs before the link passes so a
//! follow-up hoist can claim the vacated slots; over-removal of a
//! still-wanted entry is self-healing because everything wanted is
//! re-linked right after.
//!
//! Orphan *virtual-store directories* are deliberately not removed
//! here: they are the modules cache, swept by the throttled
//! package manager's `prune_virtual_store` pass (`modulesCacheMaxAge`).

use crate::{
    SkippedSnapshots,
    hoist::HoistedDependencies,
    prune_direct_deps::{
        PruneDirectDepsError,
        UnlinkedDependency,
        is_real_dir,
        remove_direct_dep_link,
    },
    symlink_direct_dependencies::{
        importer_root_dir,
        link_target_dir,
        validate_importer_id,
    },
};
use pnpm_config::Config;
use pnpm_lockfile::{
    ImporterDepVersion,
    Lockfile,
    PkgName,
    ProjectSnapshot,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
};
use pnpm_modules_yaml::HoistKind;
use pnpm_package_manifest::DependencyGroup;
use pnpm_reporter::{
    DependencyType,
    LogEvent,
    LogLevel,
    RemovedRoot,
    Reporter,
    RootLog,
    RootMessage,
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
};

/// Remove what a previous install materialized that the wanted lockfile
/// no longer records. See the module docs for scope; construction
/// mirrors the other `prune_*` passes.
#[derive(Debug)]
pub struct PruneStaleModules<'a> {
    pub config: &'a Config,
    pub workspace_root: &'a Path,
    /// The lockfile about to be materialized (already narrowed to the
    /// selected importers on a filtered install).
    pub wanted_lockfile: &'a Lockfile,
    pub previous: PreviousInstall<'a>,
    /// `hoistedDependencies` from the previous `.modules.yaml`; the
    /// only record of where hoist links were written, so orphan hoist
    /// cleanup is skipped without it.
    pub prior_hoisted_dependencies: Option<&'a HoistedDependencies>,
    pub wanted_hoisted_dependencies: Option<&'a HoistedDependencies>,
    /// The direct dependencies this install links. A direct dep whose
    /// group is excluded is handled by
    /// [`crate::prune_direct_deps_excluded_by_groups`], not here.
    pub linked: LinkedDirectDeps<'a>,
    /// `false` on a filtered install: the wanted lockfile then only
    /// covers the selected importers, so a global snapshot diff would
    /// misread every unselected importer's packages as orphans.
    pub prune_orphans: bool,
}

/// What the previous install resolved, and what of it that install left
/// out of `node_modules`.
#[derive(Debug, Clone, Copy)]
pub struct PreviousInstall<'a> {
    /// `<install_state_dir>/lock.yaml`.
    pub lockfile: &'a Lockfile,
    /// The snapshots of [`Self::lockfile`] it skipped, an unsupported
    /// optional dependency among them. Losing one removes nothing.
    pub skipped: &'a SkippedSnapshots,
}

/// Every group an importer snapshot records; the current lockfile was
/// written filtered by the groups of the install that produced it, so
/// its whole recorded set is subject to the diff.
const RECORDED_GROUPS: [DependencyGroup; 3] =
    [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional];

impl PruneStaleModules<'_> {
    /// Returns the count of unique orphan *packages* (dep-paths
    /// deduped down to `name@version`, matching pnpm's
    /// `orphanPkgIds`), for the caller's single `pnpm:stats`
    /// `removed` emission. `0` when the orphan diff is skipped.
    pub fn run<Reporter: self::Reporter>(self) -> Result<u64, PruneDirectDepsError> {
        StaleDirectDepLinks {
            workspace_root: self.workspace_root,
            modules_dirs: crate::ImporterModulesDirs::from_config(self.config, self.workspace_root),
            wanted_lockfile: self.wanted_lockfile,
            current_lockfile: self.previous.lockfile,
            linked: self.linked,
            dedupe_direct_deps: self.config.dedupe_direct_deps,
            reported: ReportedRemovals::DroppedOrUnlinked { skipped: self.previous.skipped },
            slot_dirs: [self.config.virtual_store_dir(), &self.config.global_virtual_store_dir],
        }
        .unlink::<Reporter>()?;

        if !self.prune_orphans {
            return Ok(0);
        }
        self.prune_orphan_entries()
    }

    fn prune_orphan_entries(&self) -> Result<u64, PruneDirectDepsError> {
        let dirs = HoistDirs {
            modules_dirs: &crate::ImporterModulesDirs::from_config(
                self.config,
                self.workspace_root,
            ),
            private: &self.config.install_state_dir.join("node_modules"),
            public: &self.config.modules_dir,
        };
        dirs.prune_stale_aliases(
            self.prior_hoisted_dependencies.into_iter().flatten(),
            self.wanted_hoisted_dependencies,
        )?;
        Ok(orphan_package_count(self.wanted_lockfile, self.previous))
    }
}

/// The direct-dependency links a previous install wrote that the wanted
/// lockfile no longer records at the same version, or that the workspace
/// root now provides under `dedupeDirectDeps`. Both linkers write these
/// links to the importer's modules directory, and both prune them here.
pub(crate) struct StaleDirectDepLinks<'a> {
    pub workspace_root: &'a Path,
    pub modules_dirs: crate::ImporterModulesDirs,
    pub wanted_lockfile: &'a Lockfile,
    pub current_lockfile: &'a Lockfile,
    pub linked: LinkedDirectDeps<'a>,
    pub dedupe_direct_deps: bool,
    pub reported: ReportedRemovals<'a>,
    /// The virtual stores an install places slots in, so a link into one is
    /// a link an install made.
    pub slot_dirs: [&'a Path; 2],
}

/// Which removals [`StaleDirectDepLinks::unlink`] reports.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ReportedRemovals<'a> {
    /// Every dependency the previous install linked that this one does not,
    /// and every link the pass removed. `skipped` is what the previous install
    /// left out. A link the root provides stays in the lockfile, so only its
    /// removal is a change to report.
    DroppedOrUnlinked { skipped: &'a SkippedSnapshots },
    /// The `link:` dependencies whose link the pass removed. The hoisted
    /// linker reports its other removals from
    /// [`crate::report_direct_dependency_changes`].
    UnlinkedLinkDependencies,
}

impl ReportedRemovals<'_> {
    fn includes(
        self,
        (alias, version): (&PkgName, &ImporterDepVersion),
        still_wanted: bool,
        unlinked: bool,
    ) -> bool {
        match self {
            ReportedRemovals::DroppedOrUnlinked { skipped } => {
                let key = version.resolved_key(alias);
                let was_skipped = key.is_some_and(|key| skipped.contains(&key));
                unlinked || !(still_wanted || was_skipped)
            }
            ReportedRemovals::UnlinkedLinkDependencies => {
                unlinked && matches!(version, ImporterDepVersion::Link(_))
            }
        }
    }
}

impl<'a> StaleDirectDepLinks<'a> {
    /// Unlinks the stale links of every importer both lockfiles cover,
    /// emitting a `pnpm:root` `removed` event through `Reporter` for each
    /// one [`Self::reported`] selects.
    pub(crate) fn unlink<Reporter: self::Reporter>(&self) -> Result<(), PruneDirectDepsError> {
        let wanted_root_deps = self.wanted_root_deps();
        for (importer_id, current_snapshot) in &self.current_lockfile.importers {
            // An importer the wanted lockfile doesn't cover was not
            // re-materialized; leave its links alone (the partial
            // install guard).
            let Some(wanted_snapshot) = self.wanted_lockfile.importers.get(importer_id) else {
                continue;
            };
            if validate_importer_id(importer_id).is_err() {
                continue;
            }
            let importer_dir = importer_root_dir(self.workspace_root, importer_id);
            let Some(modules_dir) =
                self.modules_dirs.confined(&self.modules_dirs.of(&importer_dir))
            else {
                continue;
            };
            let wanted_specs = self.linked.of(wanted_snapshot);
            // Root is what the others dedupe *against*; it keeps every
            // link the wanted lockfile still records.
            let dedupe_against_root =
                (importer_id != ".").then_some(wanted_root_deps.as_ref()).flatten();
            unlink_stale_direct_deps::<Reporter>(
                &modules_dir,
                &importer_dir,
                current_snapshot,
                &wanted_specs,
                dedupe_against_root,
                self.reported,
                &self.slot_dirs,
            )?;
        }
        Ok(())
    }

    /// `dedupeDirectDeps`'s removal half. The link pass only decides
    /// which links to *create*, so a sibling's link that an earlier
    /// install legitimately created has to be retired once the root
    /// starts providing the same resolution; otherwise the layout would
    /// depend on install history rather than on the manifests. Pnpm
    /// folds the same condition into this diff.
    fn wanted_root_deps(&self) -> Option<RootDeps<'a>> {
        let root_snapshot =
            self.dedupe_direct_deps.then(|| self.wanted_lockfile.importers.get("."))??;
        Some(RootDeps {
            dir: importer_root_dir(self.workspace_root, "."),
            versions: direct_deps_of(root_snapshot, self.linked.included_groups)
                .into_iter()
                .map(|(alias, spec, group)| {
                    let link_name = crate::direct_dep_link_name(root_snapshot, group, alias, spec);
                    (alias, (&spec.version, link_name))
                })
                .collect(),
        })
    }
}

/// The workspace root's wanted direct dependencies, which the other
/// importers dedupe against.
struct RootDeps<'a> {
    dir: PathBuf,
    /// Each dependency's version, and where the root links it.
    versions: HashMap<&'a PkgName, (&'a ImporterDepVersion, String)>,
}

impl RootDeps<'_> {
    /// Whether the root links `alias` at `link_name` too, and resolves it to
    /// what `version` resolves to in the importer at `importer_dir`. A
    /// `link:` version is relative to its importer, so links compare by the
    /// directory they point at, as the link pass does.
    fn provides(
        &self,
        (alias, link_name): (&PkgName, &str),
        importer_dir: &Path,
        version: &ImporterDepVersion,
    ) -> bool {
        let Some((root_version, root_link_name)) = self.versions.get(alias) else {
            return false;
        };
        if root_link_name != link_name {
            return false;
        }
        match (root_version, version) {
            (ImporterDepVersion::Link(root_target), ImporterDepVersion::Link(target)) => {
                link_target_dir(&self.dir, root_target) == link_target_dir(importer_dir, target)
            }
            _ => *root_version == version,
        }
    }
}

/// Which of an importer's direct dependencies an install links: those in
/// its dependency groups that do not resolve to a skipped snapshot.
#[derive(Debug, Clone, Copy)]
pub struct LinkedDirectDeps<'a> {
    pub included_groups: &'a [DependencyGroup],
    /// The snapshots the install does not materialize. A link a previous
    /// install created for one of them is stale.
    pub skipped: &'a SkippedSnapshots,
}

impl<'a> LinkedDirectDeps<'a> {
    /// Each linked dependency of `snapshot`, with where it is linked.
    fn of(self, snapshot: &'a ProjectSnapshot) -> Vec<LinkedDep<'a>> {
        direct_deps_of(snapshot, self.included_groups)
            .into_iter()
            .filter(|(alias, spec, _)| {
                spec.version
                    .resolved_key(alias)
                    .is_none_or(|key| !self.skipped.contains(&key))
            })
            .map(|(alias, spec, group)| LinkedDep {
                alias,
                spec,
                link_name: crate::direct_dep_link_name(snapshot, group, alias, spec),
            })
            .collect()
    }
}

/// A direct dependency an install links, at `link_name` under the
/// importer's `node_modules`.
struct LinkedDep<'a> {
    alias: &'a PkgName,
    spec: &'a ResolvedDependencySpec,
    link_name: String,
}

/// The directories that hold an install's private and public hoist links.
pub(crate) struct HoistDirs<'a> {
    pub modules_dirs: &'a crate::ImporterModulesDirs,
    pub private: &'a Path,
    pub public: &'a Path,
}

impl HoistDirs<'_> {
    pub(crate) fn prune_stale_aliases<'a>(
        &self,
        prior: impl Iterator<Item = (&'a String, &'a indexmap::IndexMap<String, HoistKind>)>,
        wanted: Option<&HoistedDependencies>,
    ) -> Result<(), PruneDirectDepsError> {
        let private_dir = self.modules_dirs.confined(self.private);
        let public_dir = self.modules_dirs.confined(self.public);
        for (owner, aliases) in prior {
            prune_owner_aliases(
                aliases,
                wanted.and_then(|deps| deps.get(owner)),
                private_dir.as_deref(),
                public_dir.as_deref(),
            )?;
        }
        Ok(())
    }
}

fn prune_owner_aliases(
    prior: &indexmap::IndexMap<String, HoistKind>,
    wanted: Option<&indexmap::IndexMap<String, HoistKind>>,
    private_dir: Option<&Path>,
    public_dir: Option<&Path>,
) -> Result<(), PruneDirectDepsError> {
    for (alias, kind) in prior {
        if wanted.is_some_and(|aliases| aliases.get(alias) == Some(kind)) {
            continue;
        }
        let target_dir = match kind {
            HoistKind::Private => private_dir,
            HoistKind::Public => public_dir,
        };
        let Some(target_dir) = target_dir else { continue };
        remove_direct_dep_link(target_dir, alias)?;
        remove_emptied_scope_dir(target_dir, alias);
    }
    Ok(())
}

/// Remove the directories that held the link at `link_name`, such as the
/// `@scope` directory of a scoped alias, once its removal emptied them. A
/// removal fails, and keeps the directory, while other links are in it.
pub(crate) fn remove_emptied_scope_dir(target_dir: &Path, link_name: &str) {
    let mut name = link_name;
    while let Some((parent, _)) = name.rsplit_once('/') {
        let parent_dir = target_dir.join(parent);
        let confined = is_real_dir(&parent_dir)
            && crate::prune_direct_deps::is_confined(target_dir, &parent_dir);
        if !confined || std::fs::remove_dir(parent_dir).is_err() {
            return;
        }
        name = parent;
    }
}

/// Unlink every direct dep of one importer that the wanted lockfile no
/// longer records at the same version, or that the root now provides.
fn unlink_stale_direct_deps<Reporter: self::Reporter>(
    modules_dir: &Path,
    importer_dir: &Path,
    current_snapshot: &ProjectSnapshot,
    wanted_specs: &[LinkedDep<'_>],
    dedupe_against_root: Option<&RootDeps<'_>>,
    reported: ReportedRemovals<'_>,
    slot_dirs: &[&Path],
) -> Result<(), PruneDirectDepsError> {
    for (alias, current_spec, group) in direct_deps_of(current_snapshot, &RECORDED_GROUPS) {
        let link_name = crate::direct_dep_link_name(current_snapshot, group, alias, current_spec);
        let still_wanted = is_still_wanted(alias, current_spec, &link_name, wanted_specs);
        let deduped_by_root = dedupe_against_root.is_some_and(|root_deps| {
            root_deps.provides((alias, &link_name), importer_dir, &current_spec.version)
        });
        if still_wanted && !deduped_by_root {
            remove_link_at_tool_alias(modules_dir, (alias, &link_name), current_spec, slot_dirs)?;
            continue;
        }
        let unlinked = remove_direct_dep_link(modules_dir, &link_name)?;
        remove_emptied_scope_dir(modules_dir, &link_name);
        if !reported.includes((alias, &current_spec.version), still_wanted, unlinked.is_some()) {
            continue;
        }
        Reporter::emit(&LogEvent::Root(RootLog {
            level: LogLevel::Debug,
            message: RootMessage::Removed {
                prefix: importer_dir.display().to_string(),
                removed: RemovedRoot {
                    registry_package: current_spec.version
                        .registry_package(alias)
                        .map(ToString::to_string),
                    name: alias.to_string(),
                    version: removed_version(current_spec, unlinked),
                    dependency_type: Some(dependency_type(group)),
                },
            },
        }));
    }
    Ok(())
}

/// Remove the link an earlier pnpm made at the alias of `alias`, a tool now
/// linked at `link_name`, so the project can no longer import it. An install
/// links a package at `node_modules/<name>` of its slot in one of
/// `slot_dirs`, so only a link that names such a directory of the tool's
/// package is removed: a real directory, such as the hoisted linker's, and
/// a link of the user's own stay.
fn remove_link_at_tool_alias(
    modules_dir: &Path,
    (alias, link_name): (&PkgName, &str),
    spec: &ResolvedDependencySpec,
    slot_dirs: &[&Path],
) -> Result<(), PruneDirectDepsError> {
    let alias_name = alias.to_string();
    if link_name == alias_name {
        return Ok(());
    }
    let Some(key) = spec.version.resolved_key(alias) else { return Ok(()) };
    let slot_package = Path::new("node_modules").join(key.name.to_string());
    let installed = installed_link_target(modules_dir, &alias_name, slot_dirs)
        .is_some_and(|target| target.ends_with(&slot_package));
    if installed {
        remove_direct_dep_link(modules_dir, &alias_name)?;
        remove_emptied_scope_dir(modules_dir, &alias_name);
    }
    Ok(())
}

/// Where the link at `link_name` points, when that is inside one of
/// `slot_dirs`, so an install made it. The link's own target: a slot's
/// package directory can itself link elsewhere, such as into a clone cache.
pub(crate) fn installed_link_target(
    modules_dir: &Path,
    link_name: &str,
    slot_dirs: &[&Path],
) -> Option<PathBuf> {
    let link = crate::safe_join_modules_dir(modules_dir, link_name).ok()?;
    let target = pnpm_fs::read_symlink_dir(&link).ok()?;
    let target = pnpm_fs::lexical_normalize(
        &link
            .parent()
            .unwrap_or(modules_dir)
            .join(target),
    );
    is_in_slot_dirs(&target, slot_dirs).then_some(target)
}

/// Whether `path` is in one of `slot_dirs`, as written or, when a link such
/// as macOS's `/var` stands between them, after resolving the slot directory
/// and the directory that holds `path`. The latter can be gone.
fn is_in_slot_dirs(path: &Path, slot_dirs: &[&Path]) -> bool {
    if slot_dirs
        .iter()
        .any(|dir| path.starts_with(pnpm_fs::lexical_normalize(dir)))
    {
        return true;
    }
    let parent = path
        .parent()
        .and_then(|parent| dunce::canonicalize(parent).ok());
    slot_dirs
        .iter()
        .map(dunce::canonicalize)
        .filter_map(Result::ok)
        .any(|dir| {
            path.starts_with(&dir)
                || parent
                    .as_ref()
                    .is_some_and(|parent| parent.starts_with(&dir))
        })
}

fn is_still_wanted(
    alias: &PkgName,
    current_spec: &ResolvedDependencySpec,
    link_name: &str,
    wanted_specs: &[LinkedDep<'_>],
) -> bool {
    wanted_specs
        .iter()
        .any(|wanted| {
            wanted.alias == alias
                && wanted.spec.version == current_spec.version
                && wanted.link_name == link_name
        })
}

fn orphan_package_count(wanted_lockfile: &Lockfile, previous: PreviousInstall<'_>) -> u64 {
    let empty = HashMap::new();
    let current_snapshots = previous.lockfile.snapshots.as_ref().unwrap_or(&empty);
    let wanted_snapshots = wanted_lockfile.snapshots.as_ref().unwrap_or(&empty);
    current_snapshots
        .keys()
        .filter(|key| !wanted_snapshots.contains_key(*key))
        .filter(|key| !previous.skipped.contains(key))
        .map(|key| (&key.name, key.suffix.version()))
        .collect::<HashSet<_>>()
        .len() as u64
}

/// The `(alias, spec, group)` view of an importer snapshot, in the
/// prod → dev → optional order pnpm merges the maps in.
pub(crate) fn direct_deps_of<'a>(
    snapshot: &'a ProjectSnapshot,
    groups: &[DependencyGroup],
) -> Vec<(&'a PkgName, &'a ResolvedDependencySpec, DependencyGroup)> {
    let mut deps = Vec::new();
    let mut push = |map: &'a Option<ResolvedDependencyMap>, group: DependencyGroup| {
        if let Some(map) = map {
            deps.extend(
                map.iter()
                    .map(move |(alias, spec)| (alias, spec, group)),
            );
        }
    };
    for group in groups {
        match group {
            DependencyGroup::Prod => push(&snapshot.dependencies, DependencyGroup::Prod),
            DependencyGroup::Dev => push(&snapshot.dev_dependencies, DependencyGroup::Dev),
            DependencyGroup::Optional => {
                push(&snapshot.optional_dependencies, DependencyGroup::Optional);
            }
            DependencyGroup::Peer => {}
        }
    }
    deps
}

/// Peer-free version string for the `pnpm:root` `removed` payload,
/// the same wire formatting the `added` emit uses. A `link:` dependency
/// has no lockfile version, so it reports its unlinked package's.
fn removed_version(
    spec: &ResolvedDependencySpec,
    unlinked: Option<UnlinkedDependency>,
) -> Option<String> {
    match &spec.version {
        ImporterDepVersion::Regular(ver) => Some(ver.version().to_string()),
        ImporterDepVersion::Alias(alias) => Some(alias.suffix.version().to_string()),
        ImporterDepVersion::Link(_) => unlinked?.version,
        ImporterDepVersion::File(target) => Some(format!("file:{target}")),
    }
}

fn dependency_type(group: DependencyGroup) -> DependencyType {
    match group {
        DependencyGroup::Prod => DependencyType::Prod,
        DependencyGroup::Dev => DependencyType::Dev,
        DependencyGroup::Optional => DependencyType::Optional,
        DependencyGroup::Peer => unreachable!("peers are not an importer dependency map"),
    }
}
