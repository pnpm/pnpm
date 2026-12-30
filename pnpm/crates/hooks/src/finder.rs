use std::{
    collections::BTreeMap,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

use async_trait::async_trait;
use derive_more::{
    Display,
    Error,
};
use serde_json::Value;

use super::{
    CustomFetcher,
    CustomResolver,
    HookContext,
    HookError,
    PnpmfileHooks,
    PreResolutionHookContext,
    PreResolutionHookLogger,
    ReadPackageResult,
};

#[must_use]
pub fn find_pnpmfile(root: &Path) -> Option<std::path::PathBuf> {
    let candidates = [".pnpmfile.mjs", ".pnpmfile.cjs"];

    for name in candidates {
        let path = root.join(name);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

#[must_use]
pub fn load_pnpmfile(root: &Path) -> Option<Arc<dyn PnpmfileHooks>> {
    let file = find_pnpmfile(root)?;
    Some(Arc::new(super::node_runtime::NodeJsHooks::new(file)))
}

/// Which pnpmfiles an install runs, before any of them is read.
///
/// `global` is the user-level `globalPnpmfile`. It loads ahead of the project's
/// own and stays out of `pnpmfileChecksum`, so nothing that trusts the checksum
/// may treat it as accounted for, the same split pnpm's `requireHooks` makes
/// with `includeInChecksum: false`.
///
/// The plugins among `config_dependencies` load between the two, and count
/// toward the checksum like the project's own pnpmfile.
#[derive(Debug, Default, Clone, Copy)]
pub struct PnpmfileSelection<'a> {
    pub configured: Option<&'a [PathBuf]>,
    pub global: Option<&'a Path>,
    pub config_dependencies: Option<&'a dyn ConfigDependencyNames>,
}

/// The names a project declares under `configDependencies`, whatever each
/// entry records beside its name.
pub trait ConfigDependencyNames: std::fmt::Debug + Sync {
    fn config_dependency_names(&self) -> Box<dyn Iterator<Item = &str> + '_>;
}

impl<Value: std::fmt::Debug + Sync> ConfigDependencyNames for BTreeMap<String, Value> {
    fn config_dependency_names(&self) -> Box<dyn Iterator<Item = &str> + '_> {
        Box::new(self.keys().map(String::as_str))
    }
}

/// The pnpmfiles `selection` names under `root`, in the order their hooks
/// run: the global pnpmfile, the pnpmfiles of config-dependency plugins
/// installed under `root`, then the project's own.
#[must_use]
pub fn find_pnpmfiles(root: &Path, selection: PnpmfileSelection<'_>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = selection.global
        .map(Path::to_path_buf)
        .into_iter()
        .collect();
    let plugins = selection.config_dependencies
        .map(|dependencies| {
            calc_pnpmfile_paths_of_plugin_deps(
                &root.join("node_modules").join(".pnpm-config"),
                dependencies.config_dependency_names(),
            )
        })
        .unwrap_or_default();
    let project = match selection.configured {
        Some(configured) => configured.to_vec(),
        None => find_pnpmfile(root).into_iter().collect(),
    };
    for path in plugins.into_iter().chain(project) {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// A pnpmfile named by the `pnpmfile` setting that is not on disk. Discovery of
/// the default `.pnpmfile.mjs` / `.pnpmfile.cjs` cannot produce this: an absent
/// default means the project has no pnpmfile, while a configured path
/// that resolves to nothing is a misconfiguration the install has to report.
#[derive(Debug, Display, Error)]
#[display("pnpmfile at \"{}\" is not found", path.display())]
pub struct MissingPnpmfileError {
    pub path: PathBuf,
}

/// Report the first path named by the `pnpmfile` setting that is not on disk.
/// Every loader validates before it hands a path to Node, so a misconfigured
/// setting is reported the same way whichever hook the command reaches first.
pub fn validate_configured_pnpmfiles(
    selection: PnpmfileSelection<'_>,
) -> Result<(), MissingPnpmfileError> {
    // Discovery is the only source that may come back empty without complaint,
    // so both explicitly named sources are checked and the default is not.
    let mut named = selection.global
        .into_iter()
        .chain(
            selection.configured
                .unwrap_or(&[])
                .iter()
                .map(PathBuf::as_path),
        );
    match named.find(|path| !pnpmfile_exists(path)) {
        Some(missing) => Err(MissingPnpmfileError { path: missing.to_path_buf() }),
        None => Ok(()),
    }
}

/// Whether a configured path names a pnpmfile at all, mirroring pnpm's
/// `pnpmFileExistsSync`. The question is only "is there something here", not
/// "will Node load it": a path that exists but fails to evaluate (because the
/// pnpmfile itself requires a missing module, say) is an execution failure and
/// must keep reporting as one. Hence a bare existence test rather than
/// [`Path::is_file`], and the `.cjs` suffix pnpm appends to a path that names
/// none of the supported module extensions itself.
fn pnpmfile_exists(path: &Path) -> bool {
    let names_a_module = path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|extension| matches!(extension, "cjs" | "js" | "mjs"));
    if names_a_module {
        return path.exists();
    }
    let mut with_suffix = path.as_os_str().to_owned();
    with_suffix.push(".cjs");
    Path::new(&with_suffix).exists()
}

/// Load every pnpmfile the project runs, in the order the `pnpmfile` setting
/// lists them. `Ok(None)` means the project has no pnpmfile at all.
pub fn load_pnpmfiles(
    root: &Path,
    selection: PnpmfileSelection<'_>,
) -> Result<Option<Arc<dyn PnpmfileHooks>>, MissingPnpmfileError> {
    let paths = find_pnpmfiles(root, selection);
    validate_configured_pnpmfiles(selection)?;
    let checksum_skips = usize::from(selection.global.is_some());
    let hooks: Vec<_> = paths
        .into_iter()
        .map(load_pnpmfile_at)
        .collect();
    Ok(match (hooks.len(), checksum_skips) {
        (0, _) => None,
        // A lone project pnpmfile answers for its own checksum. Anything else
        // has to go through the wrapper, including a lone global one: its hash
        // must not become the project's.
        (1, 0) => hooks.into_iter().next(),
        _ => Some(Arc::new(CombinedPnpmfileHooks {
            workspace_hooks_from: hooks.len(),
            hooks,
            checksum_skips,
        })),
    })
}

/// The pnpmfiles an install of a workspace project with its own lockfile
/// runs: the project's own (see [`load_pnpmfiles`]), then the workspace
/// root's that are not among them, the global pnpmfile once. The
/// `pnpmfileChecksum` covers the project's pnpmfiles when they define any
/// hooks, else the workspace root's.
pub fn load_workspace_project_pnpmfiles(
    project_dir: &Path,
    workspace_root: &Path,
    selection: PnpmfileSelection<'_>,
) -> Result<Option<Arc<dyn PnpmfileHooks>>, MissingPnpmfileError> {
    validate_configured_pnpmfiles(selection)?;
    let project_paths = find_pnpmfiles(project_dir, selection);
    let workspace_paths: Vec<PathBuf> =
        find_pnpmfiles(workspace_root, PnpmfileSelection { global: None, ..selection })
            .into_iter()
            .filter(|path| !project_paths.contains(path))
            .collect();
    if workspace_paths.is_empty() {
        return load_pnpmfiles(project_dir, selection);
    }
    let workspace_hooks_from = project_paths.len();
    let hooks: Vec<_> = project_paths
        .into_iter()
        .chain(workspace_paths)
        .map(load_pnpmfile_at)
        .collect();
    Ok(Some(Arc::new(CombinedPnpmfileHooks {
        hooks,
        checksum_skips: usize::from(selection.global.is_some()),
        workspace_hooks_from,
    })))
}

/// Whether any of `hooks` exports a `hooks` object, which is what makes a
/// pnpmfile count toward `pnpmfileChecksum`.
async fn defines_hooks(hooks: &[Arc<dyn PnpmfileHooks>]) -> bool {
    for hook in hooks {
        if hook.calculate_pnpmfile_checksum().await.is_some() {
            return true;
        }
    }
    false
}

struct CombinedPnpmfileHooks {
    hooks: Vec<Arc<dyn PnpmfileHooks>>,
    /// How many leading entries of [`Self::hooks`] the checksum leaves out.
    checksum_skips: usize,
    /// Where the workspace root's hooks start (see
    /// [`load_workspace_project_pnpmfiles`]), or `hooks.len()` when there are
    /// none.
    workspace_hooks_from: usize,
}

#[async_trait]
impl PnpmfileHooks for CombinedPnpmfileHooks {
    async fn read_package(
        &self,
        mut pkg: Value,
        ctx: HookContext,
    ) -> Result<ReadPackageResult, HookError> {
        for hook in &self.hooks {
            pkg = (*hook.read_package(pkg, ctx.clone()).await?).clone();
        }
        Ok(Arc::new(pkg))
    }

    async fn after_all_resolved(
        &self,
        mut lockfile: Value,
        ctx: HookContext,
    ) -> Result<Value, HookError> {
        let mut changed = false;
        for hook in &self.hooks {
            if !hook.has_after_all_resolved().await? {
                continue;
            }
            let result = hook.after_all_resolved(lockfile.clone(), ctx.clone()).await?;
            if !result.is_null() {
                lockfile = result;
                changed = true;
            }
        }
        Ok(if changed { lockfile } else { Value::Null })
    }

    async fn update_config(&self, mut config: Value, ctx: HookContext) -> Result<Value, HookError> {
        for hook in &self.hooks {
            config = hook.update_config(config, ctx.clone()).await?;
        }
        Ok(config)
    }

    async fn pre_resolution(
        &self,
        mut ctx: PreResolutionHookContext,
        logger: PreResolutionHookLogger,
    ) -> Result<PreResolutionHookContext, HookError> {
        for hook in &self.hooks {
            if hook.has_pre_resolution().await? {
                ctx = hook.pre_resolution(ctx, logger.clone()).await?;
            }
        }
        Ok(ctx)
    }

    async fn has_read_package(&self) -> Result<bool, HookError> {
        for hook in &self.hooks {
            if hook.has_read_package().await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn has_after_all_resolved(&self) -> Result<bool, HookError> {
        for hook in &self.hooks {
            if hook.has_after_all_resolved().await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn has_scanner(&self) -> Result<bool, HookError> {
        for hook in &self.hooks {
            if hook.has_scanner().await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn scan_packages(&self, packages: &Value) -> Result<Vec<crate::Advisory>, HookError> {
        let mut advisories = Vec::new();
        for hook in &self.hooks {
            if hook.has_scanner().await? {
                advisories.extend(hook.scan_packages(packages).await?);
            }
        }
        Ok(advisories)
    }

    async fn has_pre_resolution(&self) -> Result<bool, HookError> {
        for hook in &self.hooks {
            if hook.has_pre_resolution().await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn untracked_read_package_hook(&self) -> Result<Option<bool>, HookError> {
        if self.checksum_skips == 0 {
            return Ok(None);
        }
        for hook in self.hooks.iter().take(self.checksum_skips) {
            if hook.has_read_package().await? {
                return Ok(Some(true));
            }
        }
        Ok(Some(false))
    }

    async fn calculate_pnpmfile_checksum(&self) -> Option<String> {
        let (project_hooks, workspace_hooks) = self.hooks.split_at(self.workspace_hooks_from);
        let (global_hooks, project_hooks) = project_hooks.split_at(self.checksum_skips);
        let checksummed = if defines_hooks(project_hooks).await {
            project_hooks
        } else if defines_hooks(workspace_hooks).await {
            workspace_hooks
        } else if defines_hooks(global_hooks).await {
            // A lone global pnpmfile still records a checksum, over no file.
            project_hooks
        } else {
            return None;
        };

        let mut paths: Vec<&Path> = checksummed
            .iter()
            .filter_map(|hook| hook.source_path())
            .collect();
        paths.sort_unstable();
        let hashes: Option<Vec<String>> = paths
            .into_iter()
            .map(pnpm_crypto_hash::create_hash_from_file)
            .map(Result::ok)
            .collect();
        let hashes = hashes?;
        Some(match hashes.as_slice() {
            // `createHashFromMultipleFiles` answers with the file's own hash
            // when the set holds exactly one, rather than hashing a list of
            // one hash. Excluding the global pnpmfile can leave a single
            // project file behind, so the shortcut is reachable here and the
            // two implementations have to agree on the value they record.
            [only] => only.clone(),
            _ => pnpm_crypto_hash::create_hash(&hashes.join(",")),
        })
    }

    async fn get_custom_resolvers(&self) -> Result<Vec<Arc<dyn CustomResolver>>, HookError> {
        let mut resolvers = Vec::new();
        for hook in &self.hooks {
            resolvers.extend(hook.get_custom_resolvers().await?);
        }
        Ok(resolvers)
    }

    async fn get_custom_fetchers(&self) -> Result<Vec<Arc<dyn CustomFetcher>>, HookError> {
        let mut fetchers = Vec::new();
        for hook in &self.hooks {
            fetchers.extend(hook.get_custom_fetchers().await?);
        }
        Ok(fetchers)
    }
}

/// Load a pnpmfile from an explicit path (used for config-dependency
/// plugin pnpmfiles, which live at
/// `node_modules/.pnpm-config/<plugin>/pnpmfile.{mjs,cjs}`).
#[must_use]
pub fn load_pnpmfile_at(file: PathBuf) -> Arc<dyn PnpmfileHooks> {
    Arc::new(super::node_runtime::NodeJsHooks::new(file))
}

/// Whether `name` is a pnpm plugin package; one whose pnpmfile is
/// loaded automatically when it's a config dependency:
///
/// - unscoped `pnpm-plugin-*`,
/// - scoped `@pnpm/plugin-*`,
/// - scoped `@<org>/pnpm-plugin-*`.
#[must_use]
pub fn is_plugin_name(name: &str) -> bool {
    if name.starts_with("pnpm-plugin-") {
        return true;
    }
    if !name.starts_with('@') {
        return false;
    }
    name.starts_with("@pnpm/plugin-") || name.contains("/pnpm-plugin-")
}

/// Resolve the pnpmfile paths of every plugin among `config_dep_names`,
/// in lexical order:
///
/// - `config_modules_dir` is `node_modules/.pnpm-config`.
/// - A plugin whose directory is missing (the config-dep install didn't
///   run, or hasn't yet) is skipped silently.
/// - When the directory exists, `pnpmfile.mjs` is preferred, else
///   `pnpmfile.cjs`, the `.cjs` path is yielded even when absent so the
///   caller surfaces a "pnpmfile not found" error for the misconfigured
///   plugin.
pub fn calc_pnpmfile_paths_of_plugin_deps<'a>(
    config_modules_dir: &Path,
    config_dep_names: impl IntoIterator<Item = &'a str>,
) -> Vec<PathBuf> {
    let mut names: Vec<&str> = config_dep_names
        .into_iter()
        .filter(|name| is_plugin_name(name))
        .collect();
    names.sort_unstable();
    names
        .into_iter()
        .filter_map(|name| {
            let plugin_dir = config_modules_dir.join(name);
            if !plugin_dir.exists() {
                return None;
            }
            let mjs = plugin_dir.join("pnpmfile.mjs");
            Some(if mjs.is_file() { mjs } else { plugin_dir.join("pnpmfile.cjs") })
        })
        .collect()
}

#[cfg(test)]
mod tests;
