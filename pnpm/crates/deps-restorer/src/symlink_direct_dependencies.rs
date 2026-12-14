pub(crate) use resolve::fallback_version;
pub use resolve::link_target_dir;

mod publish;
use publish::remove_publish_modules_link;

mod report;
use report::emit_root_added;

mod entry_bins;
use entry_bins::{
    link_symlinked_entry_bins,
    link_unlinked_entry_bins,
};

mod resolve;
use resolve::{
    ResolvedEntry,
    collect_resolved_entries,
    collect_resolved_targets,
};

mod task_groups;
use task_groups::{
    importer_modules_parent,
    importer_task_groups,
    merge_claimed_bins,
};

use crate::{
    SkippedSnapshots,
    SymlinkPackageError,
    VirtualStoreLayout,
    symlink_package,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_cmd_shim::{
    LinkBinsError,
    LinkBinsOptions,
};
use pnpm_lockfile::{
    ImporterDepVersion,
    PkgName,
    ProjectSnapshot,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_reporter::Reporter;
use rayon::prelude::*;
use std::{
    collections::{
        BTreeMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

/// Create the `node_modules/` symlinks for every importer in the lockfile.
///
/// For each `importers.<id>` entry:
///
/// - Resolve the importer's `rootDir = workspace_root.join(id)` (with
///   `id == "."` meaning the workspace root itself).
/// - For every direct dependency in the importer's groups, create the
///   appropriate symlink under `rootDir/node_modules/`. Snapshots that
///   resolve through the shared virtual store get a link to
///   `<virtual_store_dir>/<name>@<ver>/node_modules/<name>`. `link:`
///   snapshots (cross-importer `workspace:` deps) get a direct symlink
///   to the dependee's `rootDir`.
/// - Emit one `pnpm:root added` per direct dependency with the
///   importer's `rootDir` as the event prefix (a per-project emit).
///
/// The virtual store dir (`config.virtual_store_dir()`) stays singular
/// across the install, only the per-project `node_modules/` and its
/// symlinks fan out. By default `pnpm_config::default_install_state_dir`
/// anchors it at `<workspace_root>/node_modules/.pnpm` (matching pnpm),
/// but the actual location is whatever the resolved `Config` field
/// holds, `pnpm-workspace.yaml`'s `virtualStoreDir` can move it.
#[must_use]
pub struct SymlinkDirectDependencies<'a, DependencyGroupList>
where
    DependencyGroupList: IntoIterator<Item = DependencyGroup>,
{
    pub context: crate::ImporterLinkContext<'a>,
    pub graph: crate::ImporterDependencyGraph<'a>,
    pub policy: crate::DirectLinkPolicy<'a>,
    pub dependency_groups: DependencyGroupList,

    /// Parsed manifests recovered from the store-index prefetch
    /// ([`crate::PackageManifests`]), when the caller has them. Feeds
    /// [`crate::BinCandidates::Prefetched`] so an importer's bin
    /// pass reads no `package.json` for a prefetched dep; `None` keeps
    /// every dep on the disk-read fallback.
    pub package_manifests: Option<&'a crate::PackageManifests>,
    pub package_bins: Option<&'a crate::PackageBins>,

    /// Per-snapshot `requiresBuild` flags from the same prefetch,
    /// gating [`Self::package_manifests`]; see
    /// [`crate::BinCandidates::Prefetched`].
    pub requires_build_by_snapshot: Option<&'a crate::RequiresBuildBySnapshot>,

    /// The builds that run after this pass. See
    /// [`crate::PrefetchedBinLookup::with_scheduled_builds`].
    pub scheduled_builds: Option<&'a crate::build_modules::ScheduledBuilds<'a>>,
}

/// Error type of [`SymlinkDirectDependencies`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum SymlinkDirectDependenciesError {
    #[diagnostic(transparent)]
    LinkBins(#[error(source)] LinkBinsError),

    /// A lockfile importer key that would escape the workspace root.
    /// The lockfile spec uses POSIX relative paths for importer
    /// keys (e.g. `packages/web`); a key that is absolute, contains
    /// `..` traversal, or carries a Windows drive prefix is treated
    /// as a malformed lockfile so we don't end up creating
    /// `node_modules` outside the workspace. The importer keys a
    /// conforming lockfile writes are always relative POSIX paths
    /// under the workspace root, so this check never rejects valid
    /// input.
    #[display("Refusing to install importer with unsafe path key {importer_id:?}")]
    #[diagnostic(
        code(ERR_PNPM_PACKAGE_MANAGER_UNSAFE_IMPORTER_PATH),
        help(
            "Importer keys in pnpm-lock.yaml must be POSIX paths relative to the workspace root (e.g. `packages/web`). Absolute paths, drive prefixes, and `..` components are rejected."
        )
    )]
    UnsafeImporterPath {
        #[error(not(source))]
        importer_id: String,
    },

    /// Surfaces a per-package symlink failure (e.g. permission denied,
    /// disk full, an existing non-symlink file).
    #[display("Failed to symlink {name:?} for importer {importer_id:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_SYMLINK_FAILED))]
    SymlinkPackage {
        importer_id: String,
        name: String,
        #[error(source)]
        source: SymlinkPackageError,
    },

    #[display("Failed to remove the modules directory link {link:?}: {source}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_REMOVE_PUBLISH_MODULES_LINK))]
    RemovePublishModulesLink {
        link: PathBuf,
        #[error(source)]
        source: std::io::Error,
    },
}

impl<DependencyGroupList> SymlinkDirectDependencies<'_, DependencyGroupList>
where
    DependencyGroupList: IntoIterator<Item = DependencyGroup>,
{
    /// Execute the subroutine.
    pub fn run<Reporter: self::Reporter>(self) -> Result<(), SymlinkDirectDependenciesError> {
        self.run_claiming_bins::<Reporter>()
            .map(|_| ())
    }

    /// Execute the subroutine and return the command names linked for each
    /// importer's modules directory.
    pub fn run_claiming_bins<Reporter: self::Reporter>(
        self,
    ) -> Result<crate::ClaimedCommands, SymlinkDirectDependenciesError> {
        // Collect once so the same group order can drive every importer.
        let dependency_groups: Vec<DependencyGroup> = self.dependency_groups.into_iter().collect();
        ImporterPass {
            context: self.context,
            graph: self.graph,
            policy: self.policy,

            dependency_groups,
            workspace_root_real: std::fs::canonicalize(self.context.workspace_root).ok(),
            modules_dirs: crate::ImporterModulesDirs::from_config(
                self.context.config,
                self.context.workspace_root,
            ),

            // One bin lookup for the whole pass: the `hasBin` gate and
            // the shim probe memo are importer-invariant.
            bin_lookup: crate::PrefetchedBinLookup::new(
                self.graph.packages,
                self.package_manifests,
                self.requires_build_by_snapshot,
            )
            .with_package_bins(self.package_bins)
            .with_scheduled_builds(self.scheduled_builds),
        }
        .run::<Reporter>()
    }
}

/// [`SymlinkDirectDependencies`] with its group list collected and its
/// bin lookup built, which every importer's pass reads.
struct ImporterPass<'a> {
    pub context: crate::ImporterLinkContext<'a>,
    pub graph: crate::ImporterDependencyGraph<'a>,
    pub policy: crate::DirectLinkPolicy<'a>,
    dependency_groups: Vec<DependencyGroup>,
    workspace_root_real: Option<PathBuf>,
    modules_dirs: crate::ImporterModulesDirs,
    bin_lookup: crate::PrefetchedBinLookup<'a>,
}

impl ImporterPass<'_> {
    fn run<Reporter: self::Reporter>(
        &self,
    ) -> Result<crate::ClaimedCommands, SymlinkDirectDependenciesError> {
        // Sorted so the fallible upfront validation below rejects a
        // hostile lockfile on a deterministic importer. `pnpm:root`
        // event order is not pinned (the per-importer work runs on
        // rayon, matching pnpm's `Promise.all` over importers) so
        // consumers key events off their `prefix`, never their order.
        let mut keys: Vec<&str> = self.graph.importers
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let root_targets = self.root_dedupe_targets(&keys);
        self.validate_importer_ids(&keys)?;

        // One rayon task per importer, mirroring pnpm's `Promise.all`
        // over `linkDirectDeps`' projects: each importer's symlink and
        // bin work is independent (dedupe compares against the *plan*
        // in `root_targets`, not the root importer's on-disk state), and
        // a serial walk would insert a fork-join barrier per importer
        // between the filesystem batches.
        let task_groups = importer_task_groups(self.context.workspace_root, keys);
        let group_results: Vec<Vec<(PathBuf, HashSet<String>)>> = task_groups
            .par_iter()
            .map(|group| {
                group.importer_ids
                    .iter()
                    .map(|importer_id| {
                        self.link_importer::<Reporter>(
                            importer_id,
                            group.real_dir.as_deref(),
                            root_targets.as_ref(),
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(merge_claimed_bins(group_results))
    }

    /// `dedupeDirectDeps` short-circuits when there is no root importer
    /// or only one importer total; there's nothing to dedupe against.
    fn root_dedupe_targets(&self, keys: &[&str]) -> Option<BTreeMap<String, PathBuf>> {
        let dedupe = self.context.config.dedupe_direct_deps
            && self.graph.importers.contains_key(".")
            && keys.len() > 1;
        dedupe.then(|| {
            root_dedupe_targets(
                self.context.layout,
                &self.graph.importers["."],
                &importer_root_dir(self.context.workspace_root, "."),
                &self.dependency_groups,
                self.graph.skipped,
                self.policy.link_only,
                self.policy.public_hoist_targets,
            )
        })
    }

    /// Reject importer keys that would escape the workspace root. A
    /// malformed (or hostile) lockfile could otherwise make `Path::join`
    /// create `node_modules` outside the workspace. `Path::join`
    /// discards the base when the RHS is absolute, and `..` components
    /// are otherwise permitted. Importer ids the caller declared as
    /// projects (see [`crate::DirectLinkPolicy::trusted_importer_ids`])
    /// skip the check, an explicitly-configured project may live
    /// outside the lockfile dir. Validated before any importer links, so
    /// a rejected lockfile writes nothing.
    fn validate_importer_ids(&self, keys: &[&str]) -> Result<(), SymlinkDirectDependenciesError> {
        for importer_id in keys {
            if !self.policy.trusted_importer_ids.is_some_and(|trusted| {
                trusted.contains(*importer_id)
            }) {
                validate_importer_id(importer_id)?;
            }
        }
        Ok(())
    }

    fn link_importer<Reporter: self::Reporter>(
        &self,
        importer_id: &str,
        real_dir: Option<&Path>,
        root_targets: Option<&BTreeMap<String, PathBuf>>,
    ) -> Result<(PathBuf, HashSet<String>), SymlinkDirectDependenciesError> {
        // Safe: the task groups were built from `importers.keys()`.
        let project_snapshot = &self.graph.importers[importer_id];
        let project_dir = importer_root_dir(self.context.workspace_root, importer_id);
        let modules_parent = importer_modules_parent(
            self.workspace_root_real.as_deref(),
            &project_dir,
            real_dir,
            importer_id,
        );
        let modules_dir = pnpm_fs::lexical_normalize(&self.modules_dirs.of(modules_parent));
        let real_modules_dir = pnpm_fs::symlinked_dir_real_path(modules_parent, &modules_dir);

        // Only non-root importers get deduped against root: the
        // root project is linked unfiltered, then each sibling's
        // list is trimmed against what root links.
        let dedupe_against = root_targets.filter(|_| importer_id != ".");

        let claimed = link_one_importer::<Reporter>(
            importer_id,
            self.context.layout,
            project_snapshot,
            self.graph,
            &project_dir,
            real_modules_dir.as_deref().unwrap_or(&modules_dir),
            self.dependency_groups.iter().copied(),
            self.policy.link_only,
            dedupe_against,
            self.context.config.symlink,
            self.context.link_options,
            &self.bin_lookup,
        )?;
        if self.context.config.symlink {
            remove_publish_modules_link(project_snapshot, &project_dir, &modules_dir)?;
        }
        Ok((modules_dir, claimed))
    }
}

/// What the root importer resolves each alias to, for the
/// `dedupeDirectDeps` comparison.
///
/// Publicly-hoisted aliases are folded in alongside root's direct deps.
/// Pnpm's `linkDirectDepsAndDedupe` reads root's `node_modules/` after
/// the hoist pass populates it, so its dedupe naturally covers both
/// kinds; pacquet runs hoist *after* this step, so the caller
/// pre-computes the hoist plan and feeds the public-side targets here.
/// Direct deps win on collision, a root direct dep won't be silently
/// overwritten by a hoist plan entry that resolves to a different slot.
fn root_dedupe_targets(
    layout: &VirtualStoreLayout,
    root_snapshot: &ProjectSnapshot,
    root_project_dir: &Path,
    dependency_groups: &[DependencyGroup],
    skipped: &SkippedSnapshots,
    link_only: bool,
    public_hoist_targets: Option<&BTreeMap<String, PathBuf>>,
) -> BTreeMap<String, PathBuf> {
    let mut targets = collect_resolved_targets(
        layout,
        root_snapshot,
        root_project_dir,
        dependency_groups.iter().copied(),
        skipped,
        link_only,
    );
    for (alias, target) in public_hoist_targets.into_iter().flatten() {
        targets.entry(alias.clone()).or_insert_with(|| target.clone());
    }
    targets
}

/// Reject a lockfile importer key that cannot be safely joined onto the
/// lockfile dir: absolute paths, Windows drive prefixes, backslash
/// separators, and `..` traversal segments. `.` (the root importer) and any
/// ordinary POSIX-relative sub-path are accepted. Callers that turn an
/// importer key into an on-disk path (via [`importer_root_dir`]) must run
/// this first when the key comes from an untrusted lockfile.
pub fn validate_importer_id(importer_id: &str) -> Result<(), SymlinkDirectDependenciesError> {
    let unsafe_path = || SymlinkDirectDependenciesError::UnsafeImporterPath {
        importer_id: importer_id.to_string(),
    };

    // `.` is the canonical root importer key. An empty string is
    // non-standard (pnpm never writes one) and conflating it with
    // `.` would mask malformed lockfiles, so reject it explicitly.
    if importer_id == "." {
        return Ok(());
    }
    if importer_id.is_empty() {
        return Err(unsafe_path());
    }

    // Absolute POSIX path. Pnpm writes relative paths; an absolute
    // value would cause `Path::join` to discard `workspace_root`.
    if importer_id.starts_with('/') {
        return Err(unsafe_path());
    }
    // Windows drive prefix (e.g. `C:` or `C:/foo`). Same blast radius
    // as the absolute POSIX case on Windows hosts.
    let bytes = importer_id.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(unsafe_path());
    }
    // Backslash separator. Pnpm writes POSIX `/`; a backslash key
    // would be either a Windows-native path or pnpm-incompatible
    // garbage.
    if importer_id.contains('\\') {
        return Err(unsafe_path());
    }
    // Any `..` segment (mirrors `path::Component::ParentDir` rejection),
    // plus the non-canonical forms `.` and the empty segment (`a//b`,
    // a trailing `/`). Pnpm only ever writes canonical relative keys,
    // and a non-canonical key is not just malformed: two distinct keys
    // like `packages/a` and `packages/./a` resolve to one directory,
    // and the importers now link concurrently, aliased keys would
    // race their symlink and `.bin` writes against each other.
    for segment in importer_id.split('/') {
        if segment == ".." || segment == "." || segment.is_empty() {
            return Err(unsafe_path());
        }
    }

    Ok(())
}

/// Collect the direct-dependency *names* for `snapshot`, applying
/// the same first-wins / skipped / link-vs-regular filters that
/// The per-importer linker uses to drive the
/// symlink + bin-link pass. Public so the post-`BuildModules`
/// top-level bin pass in [`crate::InstallFrozenLockfile::run`]
/// can run with the same per-importer name set the symlink phase
/// saw, without re-implementing the filter logic in two places.
///
/// `link_only` mirrors the [`crate::DirectLinkPolicy::link_only`]
/// flag, when `true`, only `link:` workspace siblings survive the
/// filter (used by the hoisted-linker re-link pass; the regular
/// deps live as real directories under
/// `<importer>/node_modules/<alias>` already and don't need the
/// symlink-targeted filter).
pub fn direct_dep_names_for_importer<Iter>(
    snapshot: &ProjectSnapshot,
    dependency_groups: Iter,
    skipped: &SkippedSnapshots,
    link_only: bool,
) -> Vec<String>
where
    Iter: IntoIterator<Item = DependencyGroup>,
{
    let mut seen: HashSet<&PkgName> = HashSet::new();
    dependency_groups
        .into_iter()
        .filter(|group| !matches!(group, DependencyGroup::Peer))
        .flat_map(|group| {
            snapshot
                .get_map_by_group(group)
                .into_iter()
                .flatten()
                .map(move |(name, spec)| (name, spec, group))
        })
        .filter(|(name, _, _)| seen.insert(*name))
        .filter(|(name, spec, _)| match spec.version.resolved_key(name) {
            Some(resolved) => !skipped.contains(&resolved),
            // `link:` deps have no virtual-store slot and so cannot be
            // in `skipped`, keep them.
            None => true,
        })
        .filter(
            |(_, spec, _)| {
                if link_only { matches!(spec.version, ImporterDepVersion::Link(_)) } else { true }
            },
        )
        .map(|(name, spec, group)| direct_dep_link_name(snapshot, group, name, spec))
        .collect()
}

/// The directory under an importer's `node_modules` that holds the links
/// of its [tools](ProjectSnapshot::tools). No package is named with a
/// leading dot, so project code cannot import a tool.
pub const TOOLS_DIR: &str = ".tools";

/// The alias behind `link_name`, a name [`direct_dep_link_name`] gives. The
/// hoisted linker places a tool at its alias, as it places every other
/// dependency.
#[must_use]
pub fn link_name_alias(link_name: &str) -> &str {
    link_name
        .strip_prefix(TOOLS_DIR)
        .and_then(|alias| alias.strip_prefix('/'))
        .unwrap_or(link_name)
}

/// Where the direct dependency `name`, the entry `spec` of `snapshot`'s
/// `group`, is linked, relative to the importer's `node_modules`: the
/// alias, or the alias under [`TOOLS_DIR`] for a tool.
#[must_use]
pub fn direct_dep_link_name(
    snapshot: &ProjectSnapshot,
    group: DependencyGroup,
    name: &PkgName,
    spec: &pnpm_lockfile::ResolvedDependencySpec,
) -> String {
    if snapshot.is_tool(group, name, spec) {
        format!("{TOOLS_DIR}/{name}")
    } else {
        name.to_string()
    }
}

/// Resolve `importer_id` (a lockfile key) against the workspace root.
///
/// Pnpm's lockfile spec uses `"."` for the root importer and
/// forward-slash POSIX paths for sub-importers. Mirroring that here
/// keeps lockfiles written by pacquet and pnpm interchangeable. The
/// returned path is platform-native (`Path::join` handles the
/// conversion on Windows).
#[must_use]
pub fn importer_root_dir(workspace_root: &Path, importer_id: &str) -> PathBuf {
    if importer_id == "." {
        workspace_root.to_path_buf()
    } else {
        // `importer_id` is POSIX in the lockfile; `Path::join` accepts
        // forward slashes and converts to native separators. The
        // empty-key case is rejected upstream by
        // [`crate::validate_importer_id`], so this branch only runs on
        // POSIX-relative sub-importer paths.
        workspace_root.join(importer_id)
    }
}

#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "`prefix` is copied only for an entry whose link was not reused, after the early return, and the caller shares it across a parallel loop, so an owned parameter would allocate for every entry."
    )
)]
fn link_resolved_entry<Reporter: self::Reporter>(
    entry: &ResolvedEntry<'_>,
    importer_id: &str,
    modules_dir: &Path,
    symlink: bool,
    graph: &crate::ImporterDependencyGraph<'_>,
    prefix: &str,
) -> Result<(), SymlinkDirectDependenciesError> {
    let ResolvedEntry { name_str, target, link_name, .. } = entry;

    if symlink {
        let outcome = symlink_package(target, &modules_dir.join(link_name))
            .map_err(|source| SymlinkDirectDependenciesError::SymlinkPackage {
                importer_id: importer_id.to_string(),
                name: name_str.clone(),
                source,
            })?;

        if outcome.reused {
            return Ok(());
        }
    }

    emit_root_added::<Reporter>(entry, graph, prefix.to_owned());
    Ok(())
}

// Absolute target paths make lexical equality sufficient; deduped entries also lose their bins.
fn dedupe_resolved_entries<'a>(
    entries: Vec<ResolvedEntry<'a>>,
    dedupe_against: Option<&BTreeMap<String, PathBuf>>,
) -> Vec<ResolvedEntry<'a>> {
    if let Some(root_targets) = dedupe_against {
        entries
            .into_iter()
            .filter(|entry| {
                root_targets
                    .get(&entry.link_name)
                    .is_none_or(|root_target| root_target != &entry.target)
            })
            .collect()
    } else {
        entries
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "the parameters are independent inputs; bundling them into a struct would not improve clarity"
)]
fn link_one_importer<Reporter: self::Reporter>(
    importer_id: &str,
    layout: &VirtualStoreLayout,
    project_snapshot: &ProjectSnapshot,
    graph: crate::ImporterDependencyGraph<'_>,
    project_dir: &Path,
    modules_dir: &Path,
    dependency_groups: impl IntoIterator<Item = DependencyGroup>,
    link_only: bool,
    dedupe_against: Option<&BTreeMap<String, PathBuf>>,
    symlink: bool,
    link_options: &LinkBinsOptions,
    bin_lookup: &crate::PrefetchedBinLookup<'_>,
) -> Result<HashSet<String>, SymlinkDirectDependenciesError> {
    let entries = collect_resolved_entries(
        layout,
        project_snapshot,
        project_dir,
        dependency_groups,
        graph.skipped,
        link_only,
    );

    let entries = dedupe_resolved_entries(entries, dedupe_against);

    // `prefix` for the `pnpm:root` envelope: the project's `rootDir`
    // so the reporter can scope progress to the right project,
    // `lockfileDir` is reserved for the install-wide stage / summary
    // events.
    let prefix = project_dir.to_string_lossy().into_owned();

    // `try_for_each` short-circuits on the first error and returns it
    // to the caller. The full result collection forces every task to
    // settle before we surface a single error.
    entries
        .par_iter()
        .try_for_each(|entry| -> Result<(), SymlinkDirectDependenciesError> {
            link_resolved_entry::<Reporter>(
                entry,
                importer_id,
                modules_dir,
                symlink,
                &graph,
                &prefix,
            )
        })?;

    if symlink {
        link_symlinked_entry_bins(modules_dir, &entries, bin_lookup, link_options)
    } else {
        link_unlinked_entry_bins(modules_dir, &entries, link_options)
    }
    .map_err(SymlinkDirectDependenciesError::LinkBins)
}

#[cfg(test)]
mod tests;
