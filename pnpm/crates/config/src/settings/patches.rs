use crate::Config;
use indexmap::IndexMap;
use pnpm_patching_config::{
    CalcPatchHashError,
    PatchGroupRecord,
    PatchInput,
    ResolvePatchedDependenciesError,
    create_hex_hash_from_file,
    group_patched_dependencies,
    resolve_and_group,
};
use std::{
    collections::BTreeMap,
    path::{
        Path,
        PathBuf,
    },
};

impl Config {
    /// The effective [`UnusedPatchPolicy`](crate::UnusedPatchPolicy) for the workspace, honoring
    /// `allow_unused_patches` when set via CLI overrides or env vars.
    #[must_use]
    pub fn effective_unused_patch_policy(&self) -> pnpm_patching_config::UnusedPatchPolicy {
        if self.allow_unused_patches
            && self.unused_patch_policy == pnpm_patching_config::UnusedPatchPolicy::Error
        {
            pnpm_patching_config::UnusedPatchPolicy::Warn
        } else {
            self.unused_patch_policy
        }
    }

    /// `patchesDir`, relative to the workspace root.
    #[must_use]
    pub fn patches_dir_or_default(&self) -> &str {
        self.patches_dir.as_deref().unwrap_or("patches")
    }

    /// The [`UnusedPatchPolicy`](crate::UnusedPatchPolicy) of the `patchedDependencies` entry
    /// `key`.
    #[must_use]
    pub fn unused_patch_policy_of(&self, key: &str) -> pnpm_patching_config::UnusedPatchPolicy {
        self.unused_patch_policies
            .get(key)
            .copied()
            .unwrap_or_else(|| self.effective_unused_patch_policy())
    }

    /// Whether any `patchedDependencies` entry has the `prune` policy.
    #[must_use]
    pub fn prunes_unused_patches(&self) -> bool {
        self.patched_dependencies
            .iter()
            .flat_map(IndexMap::keys)
            .any(|key| {
                self.unused_patch_policy_of(key) == pnpm_patching_config::UnusedPatchPolicy::Prune
            })
    }

    pub fn resolved_patched_dependencies(
        &self,
    ) -> Result<Option<PatchGroupRecord>, ResolvePatchedDependenciesError> {
        if let Some(hashes) = self.patched_dependency_hashes_override.as_ref() {
            let groups = group_patched_dependencies(
                hashes
                    .iter()
                    .map(|(key, hash)| {
                        (key.clone(), PatchInput { hash: hash.clone(), patch_file_path: None })
                    }),
            )?;
            return Ok((!groups.is_empty()).then_some(groups));
        }
        let (Some(workspace_dir), Some(raw)) = (&self.workspace_dir, &self.patched_dependencies)
        else {
            return Ok(None);
        };
        resolve_and_group(workspace_dir, raw)
    }

    /// Resolve relative patch file paths in
    /// [`Config::patched_dependencies`] against
    /// [`Config::workspace_dir`] and hash each file, producing the
    /// `patchedDependencies` map the lockfile records: each configured
    /// key mapped to its patch file's SHA-256 hex digest.
    ///
    /// Distinct from [`Self::resolved_patched_dependencies`], which
    /// groups the same entries by package name for the resolver; this
    /// keeps the user's verbatim keys so the lockfile is byte-faithful
    /// (e.g. a bare `foo` and `foo@*` stay separate keys rather than
    /// collapsing into one group bucket).
    ///
    /// Returns `Ok(None)` when either field is unset.
    pub fn patched_dependency_hashes(
        &self,
    ) -> Result<Option<BTreeMap<String, String>>, CalcPatchHashError> {
        Ok(self
            .patched_dependency_hashes_in_config_order()?
            .map(std::iter::IntoIterator::into_iter)
            .map(std::iter::Iterator::collect))
    }

    /// Whether `key` is a `patchedDependencies` entry whose patch file lives
    /// inside an included `configDependencies` package.
    #[must_use]
    pub fn is_config_dependency_patch_key(&self, key: &str) -> bool {
        let (Some(workspace_dir), Some(raw)) = (&self.workspace_dir, &self.patched_dependencies)
        else {
            return false;
        };
        let Some(rel_or_abs) = raw.get(key) else {
            return false;
        };
        let dirs = self.config_dependency_patch_dirs(workspace_dir);
        !dirs.is_empty() && is_path_in_dirs(workspace_dir, rel_or_abs, &dirs)
    }

    /// The set of `patchedDependencies` keys whose patch files live inside an
    /// included `configDependencies` package.
    #[must_use]
    pub fn config_dependency_patch_keys(&self) -> std::collections::HashSet<String> {
        let (Some(workspace_dir), Some(raw)) = (&self.workspace_dir, &self.patched_dependencies)
        else {
            return std::collections::HashSet::new();
        };
        let dirs = self.config_dependency_patch_dirs(workspace_dir);
        if dirs.is_empty() {
            return std::collections::HashSet::new();
        }
        raw.iter()
            .filter(|(_, rel_or_abs)| is_path_in_dirs(workspace_dir, rel_or_abs, &dirs))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Resolve and hash configured patches, skipping `configDependencies`
    /// entries for which `include_config_dep_key(key)` returns `false`.
    pub fn patched_dependency_hashes_matching(
        &self,
        mut include_config_dep_key: impl FnMut(&str) -> bool,
    ) -> Result<Option<BTreeMap<String, String>>, CalcPatchHashError> {
        let config_dep_keys = self.config_dependency_patch_keys();
        if let Some(hashes) = self.patched_dependency_hashes_override.as_ref() {
            let filtered: BTreeMap<String, String> = hashes
                .iter()
                .filter(|(key, _)| !config_dep_keys.contains(*key) || include_config_dep_key(key))
                .map(|(key, hash)| (key.clone(), hash.clone()))
                .collect();
            return Ok((!filtered.is_empty()).then_some(filtered));
        }
        let (Some(workspace_dir), Some(raw)) = (&self.workspace_dir, &self.patched_dependencies)
        else {
            return Ok(None);
        };
        let mut hashes = BTreeMap::new();
        for (key, rel_or_abs) in raw {
            if config_dep_keys.contains(key) && !include_config_dep_key(key) {
                continue;
            }
            let path = resolve_patch_file(workspace_dir, rel_or_abs);
            hashes.insert(key.clone(), create_hex_hash_from_file(&path)?);
        }
        Ok((!hashes.is_empty()).then_some(hashes))
    }

    fn config_dependency_patch_dirs(&self, workspace_dir: &Path) -> Vec<PathBuf> {
        let Some(includes) = &self.workspace_includes else {
            return Vec::new();
        };
        includes
            .packages()
            .map(|(name, _)| {
                pnpm_fs::lexical_normalize(&pnpm_workspace::config_dependency_dir(
                    workspace_dir,
                    name,
                ))
            })
            .collect()
    }

    /// Return patch hashes in configured selector order.
    ///
    /// Precomputed overrides avoid file reads. Without an override, each
    /// configured patch file is hashed and any I/O or hashing error is
    /// propagated. Returns `None` when no non-empty patch configuration is
    /// available.
    pub fn patched_dependency_hashes_in_config_order(
        &self,
    ) -> Result<Option<IndexMap<String, String>>, CalcPatchHashError> {
        if let Some(hashes) = self.patched_dependency_hashes_override.as_ref() {
            return Ok((!hashes.is_empty()).then(|| hashes.clone()));
        }
        let (Some(workspace_dir), Some(raw)) = (&self.workspace_dir, &self.patched_dependencies)
        else {
            return Ok(None);
        };
        let mut hashes = IndexMap::with_capacity(raw.len());
        for (key, rel_or_abs) in raw {
            let path = resolve_patch_file(workspace_dir, rel_or_abs);
            hashes.insert(key.clone(), create_hex_hash_from_file(&path)?);
        }
        Ok((!hashes.is_empty()).then_some(hashes))
    }

    /// The patch files [`Self::patched_dependency_hashes`] hashes. Empty when
    /// [`Config::workspace_dir`] is unset.
    pub fn patch_file_paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.workspace_dir
            .as_deref()
            .zip(self.patched_dependencies.as_ref())
            .into_iter()
            .flat_map(|(workspace_dir, raw)| {
                raw.values().map(move |rel_or_abs| resolve_patch_file(workspace_dir, rel_or_abs))
            })
    }
}

fn resolve_patch_file(workspace_dir: &Path, rel_or_abs: &str) -> PathBuf {
    let candidate = Path::new(rel_or_abs);
    if candidate.is_absolute() { candidate.to_path_buf() } else { workspace_dir.join(candidate) }
}

fn is_path_in_dirs(workspace_dir: &Path, rel_or_abs: &str, dirs: &[PathBuf]) -> bool {
    if dirs.is_empty() {
        return false;
    }
    let resolved = pnpm_fs::lexical_normalize(&resolve_patch_file(workspace_dir, rel_or_abs));
    dirs.iter()
        .any(|dir| resolved.starts_with(dir))
}
