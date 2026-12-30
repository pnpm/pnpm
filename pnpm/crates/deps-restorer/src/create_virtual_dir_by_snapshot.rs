#[cfg(test)]
pub mod tests;

use crate::{
    DirCloneCache,
    ImportIndexedDirError,
    ImportIndexedDirOpts,
    SlotChildren,
    SymlinkPackageError,
    VirtualStoreLayout,
    create_symlink_layout,
    import_indexed_dir,
    safe_join_modules_dir::{
        InvalidDependencyAliasError,
        safe_join_modules_dir,
    },
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::PackageImportMethod;
use pnpm_fs::{
    is_subdir,
    is_symlink_or_junction,
    remove_symlink_dir,
};
use pnpm_lockfile::{
    PackageKey,
    PkgName,
    SnapshotEntry,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PackageImportMethod as WireImportMethod,
    ProgressLog,
    ProgressMessage,
    Reporter,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// This subroutine creates the virtual-store slot for one package and then
/// runs the two post-extraction tasks (CAS file import and intra-package
/// symlink creation) in parallel via `rayon::join`.
///
/// Symlinks don't depend on CAS file contents, only on the resolved dep graph,
/// so overlapping them with the import saves the serial symlink time per
/// snapshot (~1-3 ms). Across a big lockfile those savings stack up on the
/// install's critical-path tail.
#[must_use]
pub struct CreateVirtualDirBySnapshot<'a> {
    pub dependencies: crate::SnapshotDependencyLinks<'a>,
    pub import: crate::PackageImportOptions<'a>,
    pub source: crate::SlotImportSource,
    /// Per-install precomputed slot-directory mapping. The layout
    /// holds the root and knows how to resolve a per-snapshot slot
    /// (legacy `<root>/<flat-name>` vs GVS-shaped
    /// `<root>/<scope>/<name>/<version>/<hash>`) through a single
    /// [`VirtualStoreLayout::slot_dir`] lookup. See
    /// [`crate::VirtualStoreLayout`] for how it's built.
    pub layout: &'a VirtualStoreLayout,
    pub cas_paths: &'a pnpm_fs::CasPaths,
    /// Stable identifier for the package, e.g. `"{name}@{version}"`.
    /// Currently unused by `imported` (whose payload doesn't carry
    /// `packageId`) but kept here so future progress channels (e.g.
    /// per-package counts) can read it without rethreading.
    pub package_id: &'a str,
    /// macOS directory-clone materialization cache
    /// ([`crate::dir_clone_cache`]). `None` when the install isn't
    /// eligible ([`DirCloneCache::eligible`]) or when the caller's
    /// per-slot qualification says this slot must take the per-file
    /// import.
    pub dir_clone_cache: Option<&'a DirCloneCache<'a>>,
    #[cfg(test)]
    pub link_concurrency_probe: Option<&'a tests::LinkConcurrencyProbe>,
}

/// Error type of [`CreateVirtualDirBySnapshot`].
#[derive(Debug, Display, Error, Diagnostic)]
pub enum CreateVirtualDirError {
    #[display("Failed to create node_modules directory at {dir:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_CREATE_NODE_MODULES_DIR))]
    CreateNodeModulesDir {
        dir: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[display("Failed to create virtual store slot directory at {dir:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_CREATE_SLOT_DIR))]
    CreateSlotDir {
        dir: PathBuf,
        #[error(source)]
        error: io::Error,
    },

    #[diagnostic(transparent)]
    ImportIndexedDir(#[error(source)] ImportIndexedDirError),

    #[diagnostic(transparent)]
    SymlinkPackage(#[error(source)] SymlinkPackageError),

    /// The snapshot's package name is not a valid npm package name, so
    /// joining it under the slot's `node_modules` could escape the
    /// directory. Surfaces pnpm's `ERR_PNPM_INVALID_DEPENDENCY_NAME`.
    #[diagnostic(transparent)]
    InvalidAlias(#[error(source)] InvalidDependencyAliasError),

    #[display("Failed to remove obsolete child link at {path:?}: {error}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_REMOVE_OBSOLETE_CHILD))]
    RemoveObsoleteChild {
        path: PathBuf,
        #[error(source)]
        error: io::Error,
    },
}

impl CreateVirtualDirBySnapshot<'_> {
    /// Execute the subroutine.
    pub fn run<Reporter: self::Reporter>(self) -> Result<(), CreateVirtualDirError> {
        #[cfg(test)]
        let _link_concurrency_guard =
            self.link_concurrency_probe.map(tests::LinkConcurrencyProbe::enter);

        let slot = SlotPaths::of(self.layout, self.dependencies.package_key)?;
        create_slot_dirs(&slot.slot_dir, &slot.node_modules)?;
        let import_package = || {
            if self.source.awaits_build {
                return self.import_for_build::<Reporter>();
            }
            self.import_slot::<Reporter>(&slot.save_path, self.cas_paths)
        };
        if self.dependencies.symlink {
            // `rayon::join` runs both closures in parallel on rayon's pool,
            // returning only once both finish. `import_indexed_dir` is itself
            // a rayon par_iter over CAS entries; `create_symlink_layout` is
            // a small serial loop over dep refs.
            let (cas_result, symlink_result) = rayon::join(import_package, || {
                self.link_children(
                    self.dependencies.snapshot.dependencies.as_ref(),
                    &slot.node_modules,
                )
            });
            cas_result?;
            symlink_result?;
            if !self.dependencies.include_optional {
                self.remove_optional_children(&slot.node_modules)?;
            }
        } else {
            import_package()?;
            self.remove_all_children(&slot.node_modules)?;
        }
        self.finish::<Reporter>(&slot)
    }

    /// Execute the subroutine on a slot this install already finished with
    /// the children `placed`: only the children that differ are linked.
    pub fn run_on_placed<Reporter: self::Reporter>(
        self,
        placed: &SlotChildren,
    ) -> Result<(), CreateVirtualDirError> {
        let slot = SlotPaths::of(self.layout, self.dependencies.package_key)?;
        if self.dependencies.symlink {
            self.link_children(Some(&self.children_missing_from(placed)), &slot.node_modules)?;
            if !self.dependencies.include_optional {
                self.remove_optional_children(&slot.node_modules)?;
            }
        } else {
            self.remove_all_children(&slot.node_modules)?;
        }
        self.finish::<Reporter>(&slot)
    }

    /// The snapshot's dependencies that `placed` does not link to the same
    /// package.
    fn children_missing_from(&self, placed: &SlotChildren) -> SlotChildren {
        self.dependencies.snapshot.dependencies
            .iter()
            .flatten()
            .filter(|(alias, dependency)| {
                let linked = placed
                    .get(*alias)
                    .and_then(|linked| linked.resolve(alias));
                linked.is_none() || linked != dependency.resolve(alias)
            })
            .map(|(alias, dependency)| (alias.clone(), dependency.clone()))
            .collect()
    }

    fn finish<Reporter: self::Reporter>(
        &self,
        slot: &SlotPaths,
    ) -> Result<(), CreateVirtualDirError> {
        // Unlink children the package no longer depends on after the
        // package has materialized. The removed aliases are disjoint
        // from the package's own `node_modules/<self>` directory.
        remove_obsolete_children(
            &slot.node_modules,
            &self.dependencies.package_key.name,
            self.dependencies.removed_aliases,
        )?;

        // `pnpm:progress imported` fires one event per (resolved +
        // fetched) package once its CAFS import has finished. `to` is
        // the per-package directory
        // inside the virtual store. `method` is best-effort, pacquet
        // doesn't surface the per-package resolved method past
        // `link_file`'s install-scoped atomic, so we report the
        // optimistic value this slot's import method would resolve to in
        // a non-degraded environment (`Auto` → its platform ladder's
        // head, `CloneOrCopy` → `clone`, explicit settings as-is).
        // Refining to per-package resolution
        // would require threading the resolved method back from
        // `link_file`; tracked under <https://github.com/pnpm/pacquet/issues/347>.
        Reporter::emit(&LogEvent::Progress(ProgressLog {
            level: LogLevel::Debug,
            message: ProgressMessage::Imported {
                method: optimistic_wire_method(self.import_method()),
                requester: self.import.requester.to_owned(),
                to: slot.save_path.to_string_lossy().into_owned(),
            },
        }));

        Ok(())
    }

    /// Import the pristine package into this install's staging directory,
    /// where the build phase builds it and renames it into the slot. The
    /// staging directory is private to this install, so a leftover of a
    /// dead install that held the same token is replaced.
    fn import_for_build<Reporter: self::Reporter>(&self) -> Result<(), CreateVirtualDirError> {
        import_indexed_dir::<Reporter>(
            self.import.logged_methods,
            self.import_method(),
            &self.layout.staging_package_dir(self.dependencies.package_key),
            self.cas_paths,
            ImportIndexedDirOpts {
                force: true,
                swap_lock: self.import.swap_lock,
                ..ImportIndexedDirOpts::default()
            },
        )
        .map_err(CreateVirtualDirError::ImportIndexedDir)
    }

    fn import_method(&self) -> PackageImportMethod {
        self.import.method_for(self.source.is_mutable, self.source.needs_build)
    }

    fn import_slot<Reporter: self::Reporter>(
        &self,
        save_path: &Path,
        cas_paths: &pnpm_fs::CasPaths,
    ) -> Result<(), CreateVirtualDirError> {
        // A forced import re-imports with `force`, which the cache's
        // fresh-destination clone cannot serve. That is also a correctness
        // bar, not just a capability one:
        // `DirCloneCache::canonical_slot_ready` materializes the canonical
        // slot with `force: false`, so cloning from it could reproduce the
        // very stale bytes `--force` is meant to replace. Both callers
        // already withhold the cache through `dir_clone_cacheable`; repeating
        // it here keeps the guarantee off a caller's memory.
        if !self.source.force
            && let Some(cache) = self.dir_clone_cache
            && cache.try_import::<Reporter>(
                self.import.logged_methods,
                self.import_method(),
                self.dependencies.package_key,
                save_path,
                cas_paths,
            )
        {
            return Ok(());
        }
        let shared_slot = self.layout.is_global_slot(self.dependencies.package_key);
        // The build phase patches the slot after this import, so a copy an
        // unfinished install already patched must not be reused.
        let replaces_patched_copy =
            !shared_slot && crate::snapshot_has_patch(self.dependencies.package_key);
        if replaces_patched_copy {
            self.mark_unpatched()?;
        }
        import_indexed_dir::<Reporter>(
            self.import.logged_methods,
            self.import_method(),
            save_path,
            cas_paths,
            slot_import_opts(
                SlotForceInputs {
                    shared_slot,
                    source_is_mutable: self.source.is_mutable,
                    source_exists: self.source.source_exists,
                    force_import: self.source.force || replaces_patched_copy,
                },
                self.import.swap_lock,
            ),
        )
        .map_err(CreateVirtualDirError::ImportIndexedDir)
    }

    fn mark_unpatched(&self) -> Result<(), CreateVirtualDirError> {
        let key = self.dependencies.package_key;
        crate::slot_marker::SlotMarker::Unpatched
            .set(self.layout, key)
            .map_err(|error| CreateVirtualDirError::CreateSlotDir {
                dir: self.layout.slot_dir(key),
                error,
            })
    }

    /// Link `dependencies` and the snapshot's optional dependencies.
    fn link_children(
        &self,
        dependencies: Option<&SlotChildren>,
        node_modules: &Path,
    ) -> Result<(), CreateVirtualDirError> {
        create_symlink_layout(
            dependencies,
            self.dependencies.snapshot.optional_dependencies.as_ref(),
            self.dependencies.include_optional,
            &self.dependencies.package_key.name,
            self.dependencies.skipped,
            self.layout,
            node_modules,
        )
        .map_err(CreateVirtualDirError::SymlinkPackage)
    }

    fn remove_optional_children(&self, node_modules: &Path) -> Result<(), CreateVirtualDirError> {
        remove_obsolete_children(
            node_modules,
            &self.dependencies.package_key.name,
            self.dependencies.snapshot.optional_dependencies
                .iter()
                .flatten()
                .map(|(alias, _)| alias),
        )
    }

    fn remove_all_children(&self, node_modules: &Path) -> Result<(), CreateVirtualDirError> {
        remove_obsolete_children(
            node_modules,
            &self.dependencies.package_key.name,
            self.dependencies.snapshot.dependencies
                .iter()
                .flat_map(|dependencies| dependencies.keys())
                .chain(
                    self.dependencies.snapshot.optional_dependencies
                        .iter()
                        .flat_map(|deps| deps.keys()),
                ),
        )
    }
}

struct SlotPaths {
    slot_dir: PathBuf,
    node_modules: PathBuf,
    save_path: PathBuf,
}

impl SlotPaths {
    /// Refuses a slot outside the virtual store.
    fn of(
        layout: &VirtualStoreLayout,
        package_key: &PackageKey,
    ) -> Result<Self, CreateVirtualDirError> {
        if !layout.is_slot_contained(package_key) {
            return Err(CreateVirtualDirError::InvalidAlias(InvalidDependencyAliasError {
                modules: layout.package_store_dir().to_path_buf(),
                alias: package_key.to_string(),
            }));
        }
        let slot_dir = layout.slot_dir(package_key);
        let node_modules = slot_dir.join("node_modules");
        let save_path = safe_join_modules_dir(&node_modules, &package_key.name.to_string())
            .map_err(CreateVirtualDirError::InvalidAlias)?;
        Ok(Self { slot_dir, node_modules, save_path })
    }
}

/// Two direct `mkdir`s instead of one `create_dir_all` on the deepest path:
/// the recursive form probes bottom-up with a failing `mkdir` per missing
/// ancestor before creating them top-down, which on the APFS-serialized
/// metadata path costs a large install ~3 extra syscalls per slot. The
/// virtual-store root exists (steady state), only its absence falls back to
/// the recursive form.
fn create_slot_dirs(
    slot_dir: &Path,
    virtual_node_modules_dir: &Path,
) -> Result<(), CreateVirtualDirError> {
    match fs::create_dir(slot_dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(slot_dir)
                .map_err(|error| CreateVirtualDirError::CreateSlotDir {
                    dir: slot_dir.to_path_buf(),
                    error,
                })?;
        }
        Err(error) => {
            return Err(CreateVirtualDirError::CreateSlotDir {
                dir: slot_dir.to_path_buf(),
                error,
            });
        }
    }
    match fs::create_dir(virtual_node_modules_dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(CreateVirtualDirError::CreateNodeModulesDir {
            dir: virtual_node_modules_dir.to_path_buf(),
            error,
        }),
    }
}

/// Inputs to [`slot_import_opts`]'s force decision, named instead of
/// positional: four `bool`s in a tuple stopped being safe to read at a
/// glance once `source_exists` joined `source_is_mutable`.
#[derive(Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the independent facts about a slot that decide how it is imported"
)]
struct SlotForceInputs {
    /// Other projects link the slot, so an import may find it filled.
    shared_slot: bool,
    source_is_mutable: bool,
    /// See [`crate::SlotImportSource::source_exists`]. Ignored unless
    /// `source_is_mutable` is also set.
    source_exists: bool,
    force_import: bool,
}

fn slot_import_opts(
    slot: SlotForceInputs,
    swap_lock: Option<&crate::ModulesSwapLock>,
) -> ImportIndexedDirOpts<'_> {
    let SlotForceInputs {
        shared_slot,
        source_is_mutable,
        source_exists,
        force_import,
    } = slot;
    // Mutable sources can reuse a slot for different contents, so a complete
    // import may be stale.
    let safe_to_skip = shared_slot && !source_is_mutable;
    // A mutable source that is currently missing must never be forced, even by
    // force_import; see SlotImportSource::source_exists.
    if source_is_mutable && !source_exists {
        return ImportIndexedDirOpts { safe_to_skip, swap_lock, ..ImportIndexedDirOpts::default() };
    }
    if source_is_mutable || force_import {
        return ImportIndexedDirOpts {
            force: true,
            reuse_hardlinks: source_is_mutable && !force_import,
            keep_modules_dir: true,
            safe_to_skip,
            symlink_targets: source_is_mutable.then_some(crate::SymlinkTargets::Imported),
            swap_lock,
        };
    }
    ImportIndexedDirOpts { safe_to_skip, swap_lock, ..ImportIndexedDirOpts::default() }
}

/// Unlink every child but the package's own `node_modules/<self>` directory.
fn remove_obsolete_children<'a>(
    virtual_node_modules_dir: &Path,
    own_name: &PkgName,
    aliases: impl IntoIterator<Item = &'a PkgName>,
) -> Result<(), CreateVirtualDirError> {
    for alias in aliases {
        if alias != own_name {
            remove_obsolete_child(virtual_node_modules_dir, alias)?;
        }
    }
    Ok(())
}

/// The import method a slot's files are actually materialized with.
///
/// A package that a lifecycle script or a patch is still going to write must
/// not share inodes with the source its files were imported from: a hard link
/// carries those writes back into the workspace directory of an injected
/// package, or into the content-addressable store for a registry package.
/// `clone-or-copy` gives the build private inodes and still lets a reflink
/// avoid a byte-for-byte copy. An explicit `copy` already gives private
/// inodes, so it is kept. pnpm v11 applies the same override to
/// `willBeBuilt` packages in `createPackageImporter`.
#[must_use]
pub fn effective_import_method(
    configured: PackageImportMethod,
    needs_build: bool,
) -> PackageImportMethod {
    if needs_build && configured != PackageImportMethod::Copy {
        PackageImportMethod::CloneOrCopy
    } else {
        configured
    }
}

/// Map pacquet's configured [`PackageImportMethod`] to the value
/// `pnpm:progress imported`'s `method` field carries. pnpm only
/// distinguishes the three resolved methods.
/// See the comment at the emit site for why this is best-effort.
#[must_use]
pub fn optimistic_wire_method(method: PackageImportMethod) -> WireImportMethod {
    match method {
        PackageImportMethod::Auto => crate::link_file::auto_optimistic_wire_method(),
        PackageImportMethod::Clone | PackageImportMethod::CloneOrCopy => WireImportMethod::Clone,
        PackageImportMethod::Hardlink => WireImportMethod::Hardlink,
        PackageImportMethod::Copy => WireImportMethod::Copy,
    }
}

/// Removes the links that point at optional snapshots whose fetch failed.
///
/// A parent's slot links its children while the downloads are still
/// running, so a link to a child that later fails to download would
/// otherwise be left dangling. Only links are removed: an alias that
/// names the parent itself, or any real directory, is left alone.
pub(crate) fn unlink_fetch_failed_children(
    snapshots: &HashMap<PackageKey, SnapshotEntry>,
    fetch_failed: &HashSet<PackageKey>,
    layout: &VirtualStoreLayout,
) -> Result<(), CreateVirtualDirError> {
    for (key, snapshot) in snapshots {
        let children = snapshot.dependencies
            .iter()
            .chain(snapshot.optional_dependencies.iter())
            .flatten();
        let mut node_modules = None;
        for (alias, dep_ref) in children {
            if alias == &key.name
                || !dep_ref
                    .resolve(alias)
                    .is_some_and(|child| fetch_failed.contains(&child))
            {
                continue;
            }
            let node_modules =
                node_modules.get_or_insert_with(|| layout.slot_dir(key).join("node_modules"));
            let is_link = safe_join_modules_dir(node_modules, &alias.to_string())
                .is_ok_and(|child| is_symlink_or_junction(&child).unwrap_or(false));
            if is_link {
                remove_obsolete_child(node_modules, alias)?;
            }
        }
    }
    Ok(())
}

/// Unlink one obsolete child from a slot's `node_modules`.
///
/// Removes the `<node_modules>/<alias>` symlink and, for a scoped
/// alias, drops the now-empty `@scope` directory (ignoring the error
/// when another scoped sibling keeps it populated). `remove_symlink_dir`
/// unlinks the symlink itself, never its target package.
///
/// Invalid npm dependency names are ignored.
fn remove_obsolete_child(
    virtual_node_modules_dir: &Path,
    alias: &PkgName,
) -> Result<(), CreateVirtualDirError> {
    let Ok(child_path) = safe_join_modules_dir(virtual_node_modules_dir, &alias.to_string()) else {
        return Ok(());
    };
    if !is_subdir(virtual_node_modules_dir, &child_path) {
        return Ok(());
    }
    match remove_symlink_dir(&child_path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(CreateVirtualDirError::RemoveObsoleteChild { path: child_path, error });
        }
    }
    if let Some(scope) = &alias.scope {
        let _ = fs::remove_dir(virtual_node_modules_dir.join(format!("@{scope}")));
    }
    Ok(())
}
