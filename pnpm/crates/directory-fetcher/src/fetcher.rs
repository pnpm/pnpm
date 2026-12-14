//! Public entry point of [`crate`]: turn a source directory into a
//! relative-path → absolute-source-path map (`files_map`) plus the
//! manifest and `requires_build` flag downstream needs to decide
//! virtual-store layout and whether to run build scripts.
//!
//! The factory and the per-call closure are collapsed into a single
//! [`DirectoryFetcher`] struct because all the configuration knobs
//! (`include_only_package_files`, `resolve_symlinks`, path containment)
//! are per-fetch values in pacquet's install dispatch.

use crate::{
    error::DirectoryFetcherError,
    walker::{
        self,
        Symlinks,
    },
};
use pnpm_package_manifest::{
    find_parent_publish_manifest,
    pkg_requires_build,
    safe_read_project_manifest_from_dir,
};
use std::{
    collections::HashMap,
    path::{
        Path,
        PathBuf,
    },
};

/// One directory-fetch request. The `directory` is the absolute
/// resolved path the caller wants packaged, the
/// `resolve(lockfile_dir, resolution.directory)` join happens at the
/// call site so this struct doesn't need to know about lockfile
/// layout.
///
/// - `include_only_package_files = true` → packlist mode
///   (`.npmignore` / `files` field / always-include filters).
/// - `resolve_symlinks = true` → follow symlinks via `realpath` (used
///   when `resolveSymlinksInInjectedDirs` is on).
/// - `preserve_symlinks = true` → list a symlink by its own path, a
///   directory link included, for a caller that recreates it. Ignored
///   under `resolve_symlinks`.
/// - `allow_path_escape = false` → reject files whose real path leaves
///   the real path of `directory`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "deferred: `preserve_symlinks` is ignored under `resolve_symlinks`, so the two are one three-way symlink policy"
)]
pub struct DirectoryFetcher {
    pub directory: PathBuf,
    pub include_only_package_files: bool,
    pub resolve_symlinks: bool,
    pub preserve_symlinks: bool,
    pub allow_path_escape: bool,
}

/// Result of [`DirectoryFetcher::run`]: the `files_map`, the manifest,
/// and the `requires_build` flag. There is no `local` flag (implicit,
/// pacquet routes locally-sourced snapshots through this fetcher only)
/// and no `package_import_method` (the install dispatcher encodes the
/// import method by which slot it writes to, not by a field on the
/// fetcher output).
///
/// `manifest` is `None` when the directory has no manifest,
/// which is valid for the Bit-workspace shape.
pub struct DirectoryFetchOutput {
    pub files_map: HashMap<String, PathBuf>,
    pub manifest: Option<serde_json::Value>,
    pub requires_build: bool,
    /// Whether `directory` was there to walk. `false` only when `directory`
    /// is a project's `publishConfig.directory` that has not been built yet;
    /// `manifest` is then that project's manifest, and `files_map` is
    /// empty because there was nothing to read, not because the directory
    /// is genuinely empty. Any other missing directory is an error. A caller that would otherwise force-reimport a
    /// mutable source (a directory dependency's content can change without
    /// the lockfile changing, so it re-imports on every install) must not
    /// do so from this empty, nonexistent-directory result: that would
    /// overwrite an already-materialized copy with nothing. Reimporting
    /// an existing, genuinely empty directory is still correct, so this
    /// flag, not `files_map.is_empty()`, is what the caller must branch
    /// on.
    pub exists: bool,
}

impl DirectoryFetcher {
    pub fn run(&self) -> Result<DirectoryFetchOutput, DirectoryFetcherError> {
        self.run_with_extra_symlink_roots(&[])
    }

    pub fn run_with_extra_symlink_roots(
        &self,
        extra_symlink_roots: &[&Path],
    ) -> Result<DirectoryFetchOutput, DirectoryFetcherError> {
        // An injected dependency whose packed content is the output of its
        // own lifecycle scripts (a project with `publishConfig.directory`
        // built by `prepare`) has no source directory on a fresh install:
        // the scripts run after linking, and the built output is imported
        // afterwards. Tolerate that not-yet-built directory instead of
        // failing the walk, so the install can proceed to run the script.
        // Any other missing directory still fails the walk below.
        let exists = self.directory
            .try_exists()
            .map_err(|source| DirectoryFetcherError::Io {
                dir: self.directory.display().to_string(),
                source,
            })?;
        if !exists
            && let Some(manifest) = find_parent_publish_manifest(&self.directory)
                .map_err(DirectoryFetcherError::ReadManifest)?
        {
            return Ok(DirectoryFetchOutput {
                files_map: HashMap::new(),
                manifest: Some(manifest),
                requires_build: false,
                exists: false,
            });
        }

        let files_map = self.walk_files(extra_symlink_roots)?;
        let manifest = safe_read_project_manifest_from_dir(&self.directory)
            .map_err(DirectoryFetcherError::ReadManifest)?;
        // `pkg_requires_build(pkg_root)` checks scripts.preinstall /
        // install / postinstall on the manifest read from disk, and
        // inspects `binding.gyp` / `.hooks/` via the filesystem at
        // `pkg_root` rather than the post-filter files_map. That
        // distinction only matters when `include_only_package_files =
        // true` AND the packlist excludes `binding.gyp` / `.hooks/`
        // from the published tarball, uncommon, but a real gap.
        // Revisit when a real package surfaces it.
        let requires_build = pkg_requires_build(&self.directory);
        Ok(DirectoryFetchOutput { files_map, manifest, requires_build, exists: true })
    }

    /// The `files_map` [`Self::run`] returns, without reading the
    /// directory's manifest unless packlist mode needs it. For a caller
    /// that only compares file listings and must not fail on a
    /// `package.json` another process is still writing.
    pub fn list_files(&self) -> Result<HashMap<String, PathBuf>, DirectoryFetcherError> {
        self.walk_files(&[])
    }

    /// Every file under [`Self::directory`], which may be reached through a
    /// symlink, with links confined to `root` instead of to the directory
    /// itself. [`Self::include_only_package_files`] and
    /// [`Self::allow_path_escape`] are not read.
    pub fn list_all_files_within(
        &self,
        root: &Path,
    ) -> Result<HashMap<String, PathBuf>, DirectoryFetcherError> {
        walker::walk_all_files_within(&self.directory, root, self.symlinks())
    }

    /// The files that `manifest` names in `main`, `browser`, and `bin` and
    /// `is_selected` rejects, as [`Self::run_with_extra_symlink_roots`] would
    /// select them if [`Self::directory`] held `manifest`: the packlist
    /// decides which entries are package files, and links are resolved like
    /// the walk resolves them. For a caller that selected the files with one
    /// manifest and installs the package with another.
    pub fn missing_entry_files(
        &self,
        manifest: &serde_json::Value,
        extra_symlink_roots: &[&Path],
        is_selected: impl Fn(&str) -> bool,
    ) -> Result<HashMap<String, PathBuf>, DirectoryFetcherError> {
        let mut files_map = walker::missing_entry_files(
            &self.directory,
            manifest,
            extra_symlink_roots,
            is_selected,
        )?;
        if !self.allow_path_escape && !files_map.is_empty() {
            walker::resolve_paths_in_directory(
                &self.directory,
                &mut files_map,
                self.symlinks(),
                extra_symlink_roots,
            )?;
        }
        Ok(files_map)
    }

    fn walk_files(
        &self,
        extra_symlink_roots: &[&Path],
    ) -> Result<HashMap<String, PathBuf>, DirectoryFetcherError> {
        let symlinks = self.symlinks();
        if self.include_only_package_files {
            let mut files_map =
                walker::walk_package_files_with_extra_roots(&self.directory, extra_symlink_roots)?;
            if !self.allow_path_escape {
                walker::resolve_paths_in_directory(
                    &self.directory,
                    &mut files_map,
                    symlinks,
                    extra_symlink_roots,
                )?;
            }
            Ok(files_map)
        } else {
            walker::walk_all_files_with_extra_roots(
                &self.directory,
                symlinks,
                self.allow_path_escape,
                extra_symlink_roots,
            )
        }
    }

    fn symlinks(&self) -> Symlinks {
        if self.resolve_symlinks {
            Symlinks::Resolve
        } else if self.preserve_symlinks {
            Symlinks::Preserve
        } else {
            Symlinks::Keep
        }
    }
}

#[cfg(test)]
mod tests;
