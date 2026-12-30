pub use self::{
    catalogs::update_config_hook_catalogs,
    package_settings::apply_config_dependency_settings,
};

use self::apply::apply_hook_delta;
use super::install_config_deps;
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
};
use pnpm_catalogs_config::get_catalogs_from_workspace_manifest;
use pnpm_config::{
    Config,
    TrustedSettings,
    WorkspaceSettings,
};
use pnpm_hooks::{
    HookContext,
    HookLogFn,
    IgnoredHook,
    PnpmfileHooks,
    finder,
};
use pnpm_network::redact_and_sanitize;
use pnpm_reporter::{
    GlobalLog,
    HookLog,
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// The pnpmfile paths that contribute hooks for `root_dir`, in
/// application order (see [`finder::find_pnpmfiles`]). Every hook applies
/// the same pnpmfile set, matching pnpm's single loaded hooks object.
pub fn resolve_pnpmfile_paths(
    config: &Config,
    root_dir: &Path,
) -> Result<Vec<PathBuf>, finder::MissingPnpmfileError> {
    if config.ignore_pnpmfile {
        return Ok(Vec::new());
    }
    let selection = pnpm_package_manager::pnpmfile_selection(config);
    finder::validate_configured_pnpmfiles(selection)?;
    Ok(finder::find_pnpmfiles(root_dir, selection))
}

/// Whether preparing configuration can run an `updateConfig` hook.
///
/// Config-dependency plugins may not be installed yet, so their future
/// pnpmfiles must be counted from the declarations rather than from disk.
pub fn may_update_config(config: &Config, root_dir: &Path) -> bool {
    if config.ignore_pnpmfile {
        return false;
    }
    let has_config_plugin = config.config_dependencies
        .as_ref()
        .map(BTreeMap::keys)
        .is_some_and(|mut keys| keys.any(|name| finder::is_plugin_name(name)));
    has_config_plugin
        || !finder::find_pnpmfiles(root_dir, pnpm_package_manager::pnpmfile_selection(config))
            .is_empty()
}

/// Load the pnpmfiles that contribute a `beforePacking` hook for
/// `root_dir` (see [`resolve_pnpmfile_paths`]), returning one shareable
/// hook handle per pnpmfile. A recursive pack loads them once and clones
/// the `Arc`s into each project so a pnpmfile's Node worker is spawned
/// once, not once per packed project.
pub fn load_before_packing_hooks(
    config: &Config,
    root_dir: &Path,
) -> Result<Vec<Arc<dyn PnpmfileHooks>>, finder::MissingPnpmfileError> {
    Ok(resolve_pnpmfile_paths(config, root_dir)?
        .into_iter()
        .map(finder::load_pnpmfile_at)
        .collect())
}

/// Install the project's `configDependencies` and apply the `updateConfig`
/// pnpmfile hooks to `config`, returning the loaded hook objects. `dir` is
/// the command's working directory; the config root is derived from it the
/// same way the install family derives it.
///
/// The entry point for commands outside the install family, each of which
/// resolves its own [`Config`]: pnpm applies `updateConfig` once per
/// invocation, before the command runs, so a hook's settings (including
/// `extraEnv` and `extraBinPaths`) reach every command's child processes.
pub async fn prepare_config<Reporter: self::Reporter>(
    config: &mut Config,
    dir: &Path,
) -> Result<Vec<Arc<dyn PnpmfileHooks>>> {
    let config_root = config.root_project_manifest_dir(dir).to_path_buf();
    install_config_deps::<Reporter>(
        config,
        &config_root,
        config.frozen_lockfile.unwrap_or(false),
        pnpm_env_installer::ConfigDepsInstallMode::Bootstrap,
    )
    .await?;
    apply_config_dependency_settings(config)?;
    run_update_config_hooks::<Reporter>(config, &config_root).await
}

/// Run the `updateConfig` pnpmfile hooks contributed by config-dependency
/// plugins and the project's own pnpmfile, applying their result to `config`.
/// The returned handles are the same loaded hook objects that ran
/// `updateConfig`, so packing can retain the original hook set when the hook
/// changes a hook-selection setting such as `ignorePnpmfile`.
///
/// A hook is handed the resolved configuration, by way of
/// [`TrustedSettings::from_resolved`] plus the non-settings views in
/// [`resolved_config_views`], so it reads what the install runs with rather
/// than one file's contribution to it.
///
/// Config round-trips through [`TrustedSettings`], so any settings key a
/// hook changes is applied back the same way `pnpm-workspace.yaml` is. Only
/// the keys a hook actually changed are applied, so values resolved from
/// `.npmrc` or CLI flags that the hooks leave untouched are not clobbered.
/// The `catalog:`/`catalogs:` blocks (which pacquet models outside
/// `WorkspaceSettings`) are seeded into the hook input and, when changed,
/// captured into [`Config::catalogs`] for install and packing commands.
pub async fn run_update_config_hooks<Reporter: self::Reporter>(
    config: &mut Config,
    root_dir: &Path,
) -> Result<Vec<Arc<dyn PnpmfileHooks>>> {
    let pnpmfiles = resolve_pnpmfile_paths(config, root_dir)
        .map_err(|error| miette::miette!(code = "ERR_PNPM_PNPMFILE_NOT_FOUND", "{error}"))?;
    let hooks: Vec<Arc<dyn PnpmfileHooks>> = pnpmfiles
        .iter()
        .cloned()
        .map(finder::load_pnpmfile_at)
        .collect();
    if pnpmfiles.is_empty() {
        return Ok(hooks);
    }

    let base_dir = hook_base_dir(config, root_dir)?;
    let mut input = TrustedSettings::from_resolved(config)
        .to_json()
        .into_diagnostic()
        .wrap_err("serialize the resolved settings for updateConfig hooks")?;
    seed_hook_input(&mut input, config, root_dir, &pnpmfiles, manifest_catalogs_value(root_dir)?)?;

    let current = execute_update_config_hooks::<Reporter>(
        &pnpmfiles,
        &hooks,
        input.clone(),
        root_dir,
        IgnoredHookWarnings::Emit,
    )
    .await?;
    adopt_hook_catalogs(config, &current)?;

    apply_hook_delta(config, &input, &current, &base_dir)?;
    warn_legacy_registries_for_config::<Reporter>(&input, &current, config);
    Ok(hooks)
}

/// Whether to warn about ignored hooks. Removed hooks always fail.
/// A repeated run skips them, so each warning appears once per command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IgnoredHookWarnings {
    Emit,
    Skip,
}

async fn execute_update_config_hooks<Reporter: self::Reporter>(
    pnpmfiles: &[PathBuf],
    hooks: &[Arc<dyn PnpmfileHooks>],
    mut current: Value,
    root_dir: &Path,
    warnings: IgnoredHookWarnings,
) -> Result<Value> {
    let prefix = root_dir.to_string_lossy().into_owned();
    let mut ignored_hooks = Vec::new();
    let mut patch_fix_tracker = patch_fix_tracker::PatchFixHookTracker::new(&current);
    for (pnpmfile, hook) in pnpmfiles.iter().zip(hooks) {
        let ctx = HookContext { log: hook_logger::<Reporter>(prefix.clone()), dir: None };
        current = hook
            .update_config(current, ctx)
            .await
            .map_err(|err| update_config_hook_error(pnpmfile, err))?;
        patch_fix_tracker.observe(&current);
        ignored_hooks.push((pnpmfile.as_path(), hook.ignored_hooks().await));
    }
    patch_fix_tracker.apply_cleared(&mut current);
    report_ignored_hooks::<Reporter>(&ignored_hooks, &prefix, warnings)?;
    Ok(current)
}

fn update_config_hook_error(pnpmfile: &Path, err: pnpm_hooks::HookError) -> miette::Report {
    match err {
        pnpm_hooks::HookError::ConfigIsUndefined { message } => {
            miette::miette!(code = "ERR_PNPM_CONFIG_IS_UNDEFINED", "{message}")
        }
        other => {
            let pnpmfile_display = pnpmfile.display();
            miette::miette!(
                code = "ERR_PNPM_PNPMFILE_FAIL",
                "running updateConfig hook from {pnpmfile_display}: {other}",
            )
        }
    }
}

pub(super) fn legacy_registries_warning(
    input: &Value,
    current: &Value,
    final_routes: &BTreeMap<String, String>,
) -> Option<String> {
    if !has_legacy_registries_update(input, current) {
        return None;
    }
    let routes = input.get("registriesByScope")?.as_object()?;
    let legacy_routes = current.get("registries")?.as_object()?;
    if !is_legacy_registry_map(legacy_routes) {
        return None;
    }
    let default_route = legacy_routes.get("default").and_then(Value::as_str);
    let unchanged_scopes =
        unchanged_legacy_scopes(routes, legacy_routes, default_route, final_routes);
    if unchanged_scopes.is_empty() {
        return None;
    }
    Some(format!(
        "The updateConfig hook changed the `registries` setting, but these routes still use their configured registry: {}. Return `registriesByScope` to replace scope routing.",
        unchanged_scopes.join(", "),
    ))
}

fn has_legacy_registries_update(input: &Value, current: &Value) -> bool {
    let scope_routes_changed = current
        .get("registriesByScope")
        .is_some_and(|routes| input.get("registriesByScope") != Some(routes));
    input.get("registries") != current.get("registries") && !scope_routes_changed
}

fn is_legacy_registry_map(legacy_routes: &serde_json::Map<String, Value>) -> bool {
    legacy_routes
        .iter()
        .all(|(key, value)| (key == "default" || key.starts_with('@')) && value.is_string())
}

fn unchanged_legacy_scopes<'a>(
    routes: &'a serde_json::Map<String, Value>,
    legacy_routes: &serde_json::Map<String, Value>,
    default_route: Option<&str>,
    final_routes: &BTreeMap<String, String>,
) -> Vec<&'a str> {
    routes
        .iter()
        .filter(|(scope, _)| {
            expected_legacy_route(scope, legacy_routes, default_route)
                .is_some_and(|expected| {
                    final_routes
                        .get(*scope)
                        .is_some_and(|route| !same_registry_route(route, expected))
                })
        })
        .map(|(scope, _)| scope.as_str())
        .collect()
}

fn same_registry_route(left: &str, right: &str) -> bool {
    normalized_registry_route(left) == normalized_registry_route(right)
}

fn normalized_registry_route(route: &str) -> String {
    let mut normalized =
        url::Url::parse(route).map(String::from).unwrap_or_else(|_| route.to_string());
    if !normalized.ends_with('/') {
        normalized.push('/');
    }
    normalized
}

fn expected_legacy_route<'a>(
    scope: &str,
    legacy_routes: &'a serde_json::Map<String, Value>,
    default_route: Option<&'a str>,
) -> Option<&'a str> {
    if scope == "default" {
        return None;
    }
    legacy_routes
        .get(scope)
        .and_then(Value::as_str)
        .or_else(|| if scope == "@jsr" { None } else { default_route })
}

pub(super) fn warn_legacy_registries<Reporter: self::Reporter>(
    input: &Value,
    current: &Value,
    final_routes: &BTreeMap<String, String>,
) {
    let Some(message) = legacy_registries_warning(input, current, final_routes) else {
        return;
    };
    Reporter::emit(&LogEvent::Global(GlobalLog { level: LogLevel::Warn, message }));
}

fn warn_legacy_registries_for_config<Reporter: self::Reporter>(
    input: &Value,
    current: &Value,
    config: &Config,
) {
    if !has_legacy_registries_update(input, current) {
        return;
    }
    let mut final_routes = config.resolved_registry_lookups().registries_by_scope;
    final_routes.insert("default".to_string(), config.registry.clone());
    warn_legacy_registries::<Reporter>(input, current, &final_routes);
}

fn report_ignored_hooks<Reporter: self::Reporter>(
    defined_by_pnpmfile: &[(&Path, Vec<IgnoredHook>)],
    prefix: &str,
    warnings: IgnoredHookWarnings,
) -> Result<()> {
    for hook in IgnoredHook::ALL {
        let pnpmfiles: Vec<String> = defined_by_pnpmfile
            .iter()
            .filter(|(_, hooks)| hooks.contains(&hook))
            .map(|(pnpmfile, _)| redact_and_sanitize(&pnpmfile.to_string_lossy()))
            .collect();
        if pnpmfiles.is_empty() {
            continue;
        }
        let pnpmfiles = pnpmfiles.join(", ");
        let message = match hook {
            IgnoredHook::FilterLog => {
                return Err(miette::miette!(
                    code = "ERR_PNPM_FILTER_LOG_REMOVED",
                    "Remove the filterLog hook from {pnpmfiles}. Use the loglevel setting to control how much pnpm reports.",
                ));
            }
            IgnoredHook::ImportPackage if warnings == IgnoredHookWarnings::Skip => continue,
            IgnoredHook::ImportPackage => format!(
                "The pnpmfile importPackage hook (defined in {pnpmfiles}) is ignored. Use the packageImportMethod setting to choose how packages are written to node_modules.",
            ),
        };
        let warning = PnpmLog { level: LogLevel::Warn, message, prefix: prefix.to_string() };
        Reporter::emit(&LogEvent::Pnpm(warning));
    }
    Ok(())
}

/// The directory relative hook-output paths resolve against: the workspace
/// manifest's for project commands that search for a workspace, else `root_dir`.
fn hook_base_dir(config: &Config, root_dir: &Path) -> Result<PathBuf> {
    if config.ignore_workspace
        || config.cli.command_target == pnpm_config::CommandTarget::GlobalPackages
    {
        return Ok(root_dir.to_path_buf());
    }
    Ok(match WorkspaceSettings::find_and_load(root_dir).into_diagnostic()? {
        Some((path, _)) => path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| root_dir.to_path_buf()),
        None => root_dir.to_path_buf(),
    })
}

/// The catalogs read from the workspace manifest (`catalog:` +
/// `catalogs:`), which `WorkspaceSettings` doesn't carry, seeded into the
/// hook input so a hook can read and extend them.
fn manifest_catalogs_value(root_dir: &Path) -> Result<Value> {
    let workspace_manifest = pnpm_workspace::read_workspace_manifest(root_dir).into_diagnostic()?;
    let yaml_catalogs = get_catalogs_from_workspace_manifest(workspace_manifest.as_ref())
        .into_diagnostic()
        .wrap_err("reading catalogs for updateConfig hooks")?;
    serde_json::to_value(&yaml_catalogs).into_diagnostic()
}

/// Settings that come only from trusted global config or its environment
/// overlay: the machine-local backup policy, the directories a symlinked
/// lockfile may be written into, and the settings of the global packages,
/// which decide the builds a global install runs. Repository-controlled hooks
/// may neither read nor rewrite them.
const HIDDEN_FROM_HOOKS: [&str; 3] =
    ["globalPackagesConfig", "macosBackup", "symlinkedLockfileTargetDirs"];

/// Seed the hook input with the values pnpm resolves outside
/// [`WorkspaceSettings`], so a hook can read and extend them. They are
/// read back out of the delta rather than through `apply_to`.
fn seed_hook_input(
    input: &mut Value,
    config: &Config,
    root_dir: &Path,
    pnpmfiles: &[PathBuf],
    catalogs: Value,
) -> Result<()> {
    let Some(object) = input.as_object_mut() else {
        return Ok(());
    };
    object.insert("catalogs".to_string(), catalogs);
    object.insert(
        "trustPolicyExcludePrune".to_string(),
        Value::Bool(config.prunes_unused_trust_exclusions()),
    );
    // PnpmBuild's `updateConfig` appends its bin dir to `extraBinPaths`
    // and sets `npm_config_nodedir` in `extraEnv`, so both have to arrive
    // carrying what pnpm already resolved.
    object.insert(
        "extraBinPaths".to_string(),
        serde_json::to_value(&config.extra_bin_paths).into_diagnostic()?,
    );
    object.insert(
        "extraEnv".to_string(),
        serde_json::to_value(&config.extra_env).into_diagnostic()?,
    );
    object.append(&mut resolved_config_views(config, root_dir).into_diagnostic()?);
    for key in HIDDEN_FROM_HOOKS {
        object.remove(key);
    }
    // The pnpmfiles being run, which is what the setting resolves to and
    // what pnpm reports, rather than only a pinned `pnpmfile` value.
    object.insert("pnpmfile".to_string(), serde_json::to_value(pnpmfiles).into_diagnostic()?);
    // The hook reads only the selectors the command line gave.
    for (key, selectors) in [("filter", &config.filter), ("filterProd", &config.filter_prod)] {
        if config.cli_settings.contains(key) {
            object.insert(key.to_string(), serde_json::to_value(selectors).into_diagnostic()?);
        }
    }
    // A setting nothing set is absent, as it is on pnpm 11, so that
    // `'key' in config` answers there and a hook doesn't read a null as a
    // configured value.
    object.retain(|_, value| !value.is_null());
    Ok(())
}

/// The resolved state an `updateConfig` hook reads that is not a settings
/// key, under the names pnpm 11 exposes it as.
///
/// These are derived from the settings rather than written by a user, so
/// [`WorkspaceSettings`] has no field for them and the write-back ignores
/// them, except registry routing, which [`apply::apply_registry_routing_changes`]
/// applies.
///
/// `configByUri` carries each registry's credentials by scope; the
/// per-registry certificate settings pnpm 11 also indexes there are absent.
fn resolved_config_views(
    config: &Config,
    root_dir: &Path,
) -> serde_json::Result<serde_json::Map<String, Value>> {
    let mut views = serde_json::Map::new();
    let mut set = |key: &str, value: Value| {
        views.insert(key.to_string(), value);
    };

    // The scope map reports the built-in `@jsr` route it resolves through and
    // the default registry every unscoped package is fetched from, which the
    // config carries as the `registry` setting. The prefix map reports only
    // the prefixes the project declares, and nothing when it declares none,
    // as pnpm 11 does.
    let mut registries_by_scope = config.resolved_registry_lookups().registries_by_scope;
    registries_by_scope.insert("default".to_string(), config.registry.clone());
    set("registriesByScope", serde_json::to_value(&registries_by_scope)?);
    if !config.registries_by_prefix.is_empty() {
        set("registriesByPrefix", serde_json::to_value(&config.registries_by_prefix)?);
    }

    set("authConfig", resolved_auth_config(config, &registries_by_scope));
    set("configByUri", serde_json::to_value(&config.registry_creds_by_uri)?);

    let dir = if config.dir.as_os_str().is_empty() { root_dir } else { &config.dir };
    set("dir", Value::String(dir.to_string_lossy().into_owned()));
    set("workspaceDir", serde_json::to_value(&config.workspace_dir)?);
    set("configDir", serde_json::to_value(&config.config_dir)?);
    set("globalPkgDir", serde_json::to_value(&config.global_pkg_dir)?);
    set("failIfNoMatch", Value::Bool(config.fail_if_no_match));
    set("useGitBranchLockfile", Value::Bool(config.use_git_branch_lockfile));
    set("workspacePackagePatterns", serde_json::to_value(&config.workspace_package_patterns)?);
    set("sideEffectsCacheRead", Value::Bool(config.side_effects_cache_read()));
    set("sideEffectsCacheWrite", Value::Bool(config.side_effects_cache_write()));
    // The settings key of the same name reports only a pinned value; a hook
    // reading it wants the directory the lockfile is actually written to.
    set(
        "lockfileDir",
        Value::String(
            config
                .lockfile_dir_for(root_dir)
                .to_string_lossy()
                .into_owned(),
        ),
    );

    Ok(views)
}

/// The raw auth keys, plus the registry rows resolved across every source,
/// so `authConfig.registry` and `authConfig['@scope:registry']` answer the
/// URL the install fetches from rather than whichever `.npmrc` line happened
/// to name one. `pnpm config list` merges them the same way.
fn resolved_auth_config(config: &Config, registries_by_scope: &BTreeMap<String, String>) -> Value {
    let mut auth_config: serde_json::Map<String, Value> = config.raw_auth_config
        .clone()
        .into_iter()
        .collect();
    for (scope, url) in registries_by_scope {
        let key =
            if scope == "default" { "registry".to_string() } else { format!("{scope}:registry") };
        auth_config.insert(key, Value::String(url.clone()));
    }
    Value::Object(auth_config)
}

/// The keys whose value the hooks changed between the serialized input
/// config and the hooks' output.
pub(super) fn config_delta(input: &Value, output: &Value) -> Value {
    let (Some(input_obj), Some(output_obj)) = (input.as_object(), output.as_object()) else {
        return output.clone();
    };
    let mut delta = serde_json::Map::new();
    for (key, value) in output_obj {
        if input_obj.get(key) != Some(value) {
            delta.insert(key.clone(), value.clone());
        }
    }
    Value::Object(delta)
}

/// A `context.log(...)` sink that forwards each hook log line to the
/// `pnpm:hook` channel, tagged with the pnpmfile it came from.
fn hook_logger<Reporter: self::Reporter>(prefix: String) -> HookLogFn {
    Arc::new(move |pnpmfile: &Path, message| {
        Reporter::emit(&LogEvent::Hook(HookLog {
            level: LogLevel::Debug,
            from: pnpmfile.to_string_lossy().into_owned(),
            hook: "updateConfig".to_string(),
            prefix: prefix.clone(),
            message,
        }));
    })
}

/// Hook output replaces the seeded catalogs, including removed entries.
fn adopt_hook_catalogs(config: &mut Config, current: &Value) -> Result<()> {
    config.catalogs = Some(catalogs::hook_output_catalogs(current)?);
    Ok(())
}

mod apply;
mod catalogs;
mod cli_skills_fields;
mod hook_added_overrides;
mod map_policy_aliases;
mod node_linker_aliases;
mod package_settings;
mod patch_fix_tracker;
mod side_effects_cache_key;
