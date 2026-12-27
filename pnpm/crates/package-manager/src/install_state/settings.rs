//! Comparing the settings a previous install recorded against the current ones.

pub(crate) use install_policy::{
    recorded_build_denial_matches,
    recorded_deny_capabilities_match,
    recorded_extend_node_path_matches,
};
pub(crate) use recorded_values::{
    catalogs_to_json,
    empty_json_object,
    filter_null_object_values,
    link_workspace_packages_to_json,
    map_node_linker,
    release_tool_hashes,
};
pub(crate) use registry_prefixes::{
    ComparedRegistryRoutes,
    ResolvedImporters,
    recorded_default_registry,
    recorded_registry_prefixes,
    recorded_registry_routes,
    recorded_registry_routes_after_install,
    records_registry_keys_of,
    records_registry_routes_of,
    registry_key_settings_differ,
};
pub(crate) use side_effects_cache_key::{
    partly_applied_side_effects_cache_key,
    recorded_side_effects_cache_key_matches,
    side_effects_cache_key_settings_of,
};

mod agent_skills;
mod equivalence;
mod install_policy;
mod recorded_values;
mod registry_prefixes;
mod side_effects_cache_key;
mod store_location;
use agent_skills::agent_skills_settings;
use equivalence::{
    allow_builds_match,
    enable_global_virtual_store_match,
    package_extensions_match,
    patched_dependencies_match,
    reference_time_moved_back,
};
use install_policy::install_policy_settings;
use recorded_values::map_trust_policy;
use side_effects_cache_key::side_effects_cache_key_settings;

use pnpm_catalogs_types::Catalogs;
use pnpm_config::{
    Config,
    NodeLinker,
    version_policy::ResolvedPackageVersions,
};
use pnpm_modules_yaml::IncludedDependencies;
use pnpm_package_is_installable::SupportedArchitectures;
use pnpm_workspace_state::{
    WorkspaceState,
    WorkspaceStateSettings,
};
use std::cell::LazyCell;

/// The workspace-state key of [`global_virtual_store_layout_version`]. It is
/// not a setting a user can name, so a message words it separately.
pub(crate) const GLOBAL_VIRTUAL_STORE_LAYOUT_VERSION_KEY: &str = "globalVirtualStoreLayoutVersion";

pub(crate) fn global_virtual_store_layout_version(config: &Config) -> Option<u8> {
    config.enable_global_virtual_store.then_some(
        pnpm_deps_restorer::GLOBAL_VIRTUAL_STORE_LAYOUT_VERSION,
    )
}

/// Whether the `supportedArchitectures` recorded by the last install
/// matches `live` (today's CLI-merged value). Read from the workspace
/// state for the frozen path's lockfile-up-to-date early return, whose
/// other guards (`wanted == current`, `.modules.yaml` consistency) cannot
/// see an architecture change: the skip set it would produce differs, so
/// the shortcut must not fire. A missing or unreadable state (`None`)
/// reports a match only when `live` is also unset, the conservative
/// direction is a full install.
pub(crate) fn recorded_supported_architectures_match(
    recorded: Option<&WorkspaceState>,
    live: Option<&SupportedArchitectures>,
) -> bool {
    let recorded =
        recorded.and_then(|state| state.settings.supported_architectures.as_ref());
    recorded
        == live
            .map(serde_json::to_value)
            .and_then(Result::ok)
            .as_ref()
}

/// Compare today's settings against what the previous install
/// recorded.
///
/// Only the fields pacquet populates via [`current_settings`]
/// participate in the comparison; the rest are listed at the end of
/// this function with the reason each is safe to skip.
///
/// pnpm iterates the full `WORKSPACE_STATE_SETTING_KEYS` list, reading a
/// key absent from the recorded state as `undefined`. So the reverse
/// scenario (pacquet wrote the state, pnpm reads it next) stays on the
/// fast path only for keys whose pnpm-resolved value is also
/// `undefined`. Every key pnpm resolves to a concrete default
/// (`excludeLinksFromLockfile` (`false`), `minimumReleaseAge` (`1440`),
/// `minimumReleaseAgeIgnoreMissingTime` (`true`)) must therefore be
/// written by [`current_settings`] and compared here, or pnpm would
/// report drift and re-run a (no-op) install on every command after a
/// pacquet install. `enableGlobalVirtualStore` is `undefined` by
/// default (concrete only under `--global`/CI), so pacquet's omit-when-
/// off encoding already matches. The `allowBuilds` coercion treats an
/// absent value as an empty map on the read side, matching pnpm's
/// tolerance of an absent `allowBuilds` key in the recorded state on
/// the write side.
/// The camelCase name (pnpm's workspace-state setting key) of the first
/// recorded setting that differs from today's config, or `None` when
/// they all match. `ignored_workspace_state_settings` lets callers skip
/// keys such as `dev` / `optional` / `production`: `pnpm run` / `pnpm
/// exec` always execute with the default dependency groups, so those
/// never match the state written by a `--prod` / `--no-optional`
/// install (pnpm's `ignoredWorkspaceStateSettings`).
pub(crate) fn first_setting_drift(
    state: &WorkspaceState,
    config: &Config,
    load_prune_versions: &dyn Fn() -> Option<ResolvedPackageVersions>,
    layout: crate::RepeatInstallLayout<'_>,
    ignored_workspace_state_settings: &[&str],
    registry_routes: ComparedRegistryRoutes,
) -> Option<&'static str> {
    let current = current_settings(
        config,
        layout.node_linker,
        layout.included,
        layout.supported_architectures,
    );
    SettingsComparison {
        recorded: &state.settings,
        live: &current,
        ignored: ignored_workspace_state_settings,
        registry_routes,
        config,
        prune_versions: LazyCell::new(load_prune_versions),
    }
    .first_drift()
}

macro_rules! return_drift_if {
    ($comparison:expr, $key:literal, $differs:expr $(,)?) => {
        if !$comparison.ignored.contains(&$key) && $differs {
            return Some($key);
        }
    };
}

mod release_policy;

struct SettingsComparison<'a> {
    recorded: &'a WorkspaceStateSettings,
    live: &'a WorkspaceStateSettings,
    ignored: &'a [&'a str],
    registry_routes: ComparedRegistryRoutes,
    config: &'a Config,
    prune_versions:
        LazyCell<Option<ResolvedPackageVersions>, &'a dyn Fn() -> Option<ResolvedPackageVersions>>,
}

impl SettingsComparison<'_> {
    fn first_drift(&self) -> Option<&'static str> {
        self.installation_drift()
            .or_else(|| self.lockfile_drift())
            .or_else(|| self.linking_drift())
            .or_else(|| self.resolution_drift())
            .or_else(|| self.workspace_policy_drift())
            .or_else(|| self.agent_skills_drift())
            .or_else(|| self.side_effects_cache_key_drift())
            .or_else(|| self.store_location_drift())
            .or_else(|| self.install_policy_drift())
    }
    fn installation_drift(&self) -> Option<&'static str> {
        let recorded = self.recorded;
        let live = self.live;

        let allow_builds_drift =
            !allow_builds_match(recorded.allow_builds.as_ref(), live.allow_builds.as_ref())
                && !self.pruned_allow_builds_match();
        return_drift_if!(self, "allowBuilds", allow_builds_drift);
        return_drift_if!(
            self,
            "autoInstallPeers",
            recorded.auto_install_peers != live.auto_install_peers
        );
        return_drift_if!(
            self,
            "dedupeDirectDeps",
            recorded.dedupe_direct_deps != live.dedupe_direct_deps
        );
        return_drift_if!(
            self,
            "dedupeInjectedDeps",
            recorded.dedupe_injected_deps != live.dedupe_injected_deps,
        );
        return_drift_if!(
            self,
            "dedupePeerDependents",
            recorded.dedupe_peer_dependents != live.dedupe_peer_dependents,
        );
        return_drift_if!(self, "dedupePeers", recorded.dedupe_peers != live.dedupe_peers);
        return_drift_if!(
            self,
            "addMissingPeerTypes",
            recorded.add_missing_peer_types != live.add_missing_peer_types,
        );
        return_drift_if!(
            self,
            "projectScopedOptionalPeers",
            recorded.project_scoped_optional_peers != live.project_scoped_optional_peers,
        );
        return_drift_if!(self, "autoDedupe", recorded.auto_dedupe != live.auto_dedupe);
        return_drift_if!(self, "dev", recorded.dev != live.dev);
        None
    }
    fn lockfile_drift(&self) -> Option<&'static str> {
        let recorded = self.recorded;
        let live = self.live;
        return_drift_if!(self, "lockfile.format", recorded.lockfile_format != live.lockfile_format);
        return_drift_if!(
            self,
            "lockfile.includeResolutionSettings",
            recorded.lockfile_include_resolution_settings
                != live.lockfile_include_resolution_settings,
        );
        return_drift_if!(
            self,
            "lockfile.integrityTarget",
            recorded.lockfile_integrity_target != live.lockfile_integrity_target,
        );
        let registry_keys_drift = registry_key_settings_differ(recorded, live);
        return_drift_if!(self, "registryPrefixes", registry_keys_drift);
        if self.registry_routes_differ() {
            return Some("registryRoutes");
        }
        let reference_time_drift = reference_time_moved_back(
            recorded.reference_time.as_deref(),
            live.reference_time.as_deref(),
            jiff::Timestamp::now(),
        );
        return_drift_if!(self, "referenceTime", reference_time_drift);
        None
    }
    fn linking_drift(&self) -> Option<&'static str> {
        let recorded = self.recorded;
        let live = self.live;
        let enable_global_virtual_store_drift = !enable_global_virtual_store_match(
            recorded.enable_global_virtual_store,
            live.enable_global_virtual_store,
        );
        return_drift_if!(self, "enableGlobalVirtualStore", enable_global_virtual_store_drift);
        return_drift_if!(
            self,
            "excludeLinksFromLockfile",
            recorded.exclude_links_from_lockfile != live.exclude_links_from_lockfile,
        );
        return_drift_if!(self, "hoistPattern", recorded.hoist_pattern != live.hoist_pattern);
        return_drift_if!(
            self,
            "sideEffectsCache.exclude",
            recorded.side_effects_cache_exclude != live.side_effects_cache_exclude,
        );

        return_drift_if!(
            self,
            "hoistWorkspacePackages",
            recorded.hoist_workspace_packages != live.hoist_workspace_packages,
        );
        return_drift_if!(
            self,
            "ignoredOptionalDependencies",
            recorded.ignored_optional_dependencies != live.ignored_optional_dependencies,
        );
        return_drift_if!(
            self,
            "injectWorkspacePackages",
            recorded.inject_workspace_packages != live.inject_workspace_packages,
        );
        return_drift_if!(
            self,
            "linkWorkspacePackages",
            recorded.link_workspace_packages != live.link_workspace_packages,
        );
        None
    }
    fn resolution_drift(&self) -> Option<&'static str> {
        let recorded = self.recorded;
        let live = self.live;
        return_drift_if!(
            self,
            "blockExoticSubdeps",
            recorded.block_exotic_subdeps != live.block_exotic_subdeps,
        );
        if let Some(drift) = self.minimum_release_age_drift() {
            return Some(drift);
        }
        return_drift_if!(
            self,
            "nodeLinker",
            recorded.node_linker != live.node_linker
                || recorded.node_linker_excluded != live.node_linker_excluded
        );
        return_drift_if!(self, "optional", recorded.optional != live.optional);
        return_drift_if!(self, "overrides", recorded.overrides != live.overrides);
        let package_extensions_drift = !package_extensions_match(
            recorded.package_extensions.as_ref(),
            live.package_extensions.as_ref(),
        );
        return_drift_if!(self, "packageExtensions", package_extensions_drift);
        return_drift_if!(
            self,
            "ghReleaseTools",
            recorded.gh_release_tools != live.gh_release_tools,
        );
        None
    }
    fn workspace_policy_drift(&self) -> Option<&'static str> {
        let recorded = self.recorded;
        let live = self.live;
        let patched_dependencies_drift =
            !patched_dependencies_match(recorded, live, self.config.workspace_dir.as_deref());
        return_drift_if!(self, "patchedDependencies", patched_dependencies_drift);
        return_drift_if!(
            self,
            "peersSuffixMaxLength",
            recorded.peers_suffix_max_length != live.peers_suffix_max_length,
        );
        return_drift_if!(
            self,
            "preferWorkspacePackages",
            recorded.prefer_workspace_packages != live.prefer_workspace_packages,
        );
        return_drift_if!(self, "production", recorded.production != live.production);
        return_drift_if!(
            self,
            "dependencyFilters",
            recorded.dependency_filters != live.dependency_filters,
        );
        return_drift_if!(
            self,
            "publicHoistPattern",
            recorded.public_hoist_pattern != live.public_hoist_pattern,
        );
        return_drift_if!(
            self,
            "supportedArchitectures",
            recorded.supported_architectures != live.supported_architectures,
        );
        self.trust_policy_drift()
    }
}

fn recorded_package_extensions(config: &Config) -> Option<serde_json::Value> {
    config.package_extensions
        .as_ref()
        .map(serde_json::to_value)
        .and_then(Result::ok)
}

/// Build the [`WorkspaceStateSettings`] that today's install would
/// write. Shared with `install::build_workspace_state` so the
/// freshness check sees the same byte shape the writer produced,
/// when one side grows a field, the other automatically does too.
pub(crate) fn current_settings(
    config: &Config,
    node_linker: NodeLinker,
    included: IncludedDependencies,
    supported_architectures: Option<&SupportedArchitectures>,
) -> WorkspaceStateSettings {
    WorkspaceStateSettings {
        allow_builds: recorded_allow_builds(config),
        auto_install_peers: Some(config.auto_install_peers),
        dedupe_direct_deps: Some(config.dedupe_direct_deps),
        dedupe_injected_deps: Some(config.dedupe_injected_deps),
        dedupe_peer_dependents: Some(config.dedupe_peer_dependents),
        dedupe_peers: Some(config.dedupe_peers),
        auto_dedupe: config.auto_dedupe.then_some(true),
        dev: Some(included.dev_dependencies),
        // Mirror pnpm's writer, which omits the key for its `undefined`
        // default and records a concrete value only when forced. pacquet
        // has no `--global` flow, so the only "on" value it ever writes
        // is `true`; an off store maps back to the omitted `None`.
        enable_global_virtual_store: config.enable_global_virtual_store.then_some(true),
        exclude_links_from_lockfile: Some(config.exclude_links_from_lockfile),
        gh_release_tools: release_tool_hashes(config),
        hoist_pattern: config.hoist_pattern.clone(),
        hoist_workspace_packages: Some(config.hoist_workspace_packages),
        ignored_optional_dependencies: config.ignored_optional_dependencies.clone(),
        add_missing_peer_types: config.add_missing_peer_types.then_some(true),
        inject_workspace_packages: Some(config.inject_workspace_packages),
        link_workspace_packages: Some(link_workspace_packages_to_json(
            config.link_workspace_packages,
        )),
        node_linker: Some(map_node_linker(node_linker)),
        node_linker_excluded: (node_linker == NodeLinker::Loaded).then(|| {
            config.node_linker_excluded.clone()
        }),
        optional: Some(included.optional_dependencies),
        overrides: recorded_overrides(config),
        package_extensions: recorded_package_extensions(config),
        patched_dependencies: config.patched_dependencies.clone(),
        peers_suffix_max_length: Some(
            u32::try_from(config.peers_suffix_max_length).unwrap_or(u32::MAX),
        ),
        prefer_workspace_packages: Some(config.prefer_workspace_packages),
        production: Some(included.dependencies),
        public_hoist_pattern: config.public_hoist_pattern.clone(),
        // The CLI-merged effective value (yaml plus `--cpu` / `--os` /
        // `--libc`), like `included` above: a change through either
        // channel re-evaluates the skipped optionals on the next run.
        supported_architectures: supported_architectures.and_then(|value| {
            serde_json::to_value(value).ok()
        }),
        ..current_policy_settings(config)
    }
}

fn recorded_allow_builds(
    config: &Config,
) -> Option<std::collections::BTreeMap<String, serde_json::Value>> {
    (!config.allow_builds.is_empty()).then(|| {
        config.allow_builds
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::Bool(*v)))
            .collect()
    })
}

fn recorded_dependency_filters(config: &Config) -> Option<Vec<String>> {
    (!config.dependency_filters.is_empty()).then(|| {
        config.dependency_filters
            .iter()
            .map(|filter| filter.from_workspace_root.clone())
            .collect()
    })
}

fn current_policy_settings(config: &Config) -> WorkspaceStateSettings {
    WorkspaceStateSettings {
        block_exotic_subdeps: Some(config.block_exotic_subdeps),
        dependency_filters: recorded_dependency_filters(config),
        lockfile_format: (config.lockfile_format == pnpm_lockfile::LockfileFormat::V13).then(
            || "v13".to_string(),
        ),
        lockfile_include_resolution_settings: config
            .lockfile_records_resolution_settings()
            .then_some(true),
        lockfile_integrity_target: (config.lockfile_integrity_target
            != pnpm_lockfile::IntegrityTarget::Resource)
            .then(|| "tar".to_string()),
        minimum_release_age: config.minimum_release_age,
        minimum_release_age_exclude: config.minimum_release_age_exclude.clone(),
        minimum_release_age_ignore_missing_time: Some(
            config.minimum_release_age_ignore_missing_time,
        ),
        // The resolved form pnpm records; see
        // `WorkspaceStateSettings::minimum_release_age_strict`.
        minimum_release_age_strict: config.minimum_release_age_strict.or_else(|| {
            config.resolved_minimum_release_age_strict().then_some(true)
        }),
        reference_time: config.reference_time
            .filter(|_| config.reference_time_applies())
            .map(|time| time.to_string()),
        project_scoped_optional_peers: config.project_scoped_optional_peers.then_some(true),
        registry_ignore_missing_time: release_policy::registry_time_settings(config),
        registry_prefixes: recorded_registry_prefixes(config),
        default_registry: recorded_default_registry(config),
        registry_routes: Some(recorded_registry_routes(config)),
        side_effects_cache_exclude: config.side_effects_cache_exclude.clone(),
        // pnpm records the raw config value, which stays `undefined`
        // until the user configures the setting, `explicit_settings` is
        // how pacquet tells its resolved default apart from a real
        // `trustPolicy: off`.
        trust_policy: config.explicit_settings
            .contains_key("trustPolicy")
            .then(|| map_trust_policy(config.trust_policy)),
        trust_policy_exclude: config.trust_policy_exclude.clone(),
        trust_policy_ignore_after: config.trust_policy_ignore_after,
        workspace_package_patterns: config.workspace_package_patterns.clone(),
        ..store_location::store_location_settings(config, recorded_by_submodules(config))
    }
}

/// The settings the submodules record, each over the next.
fn recorded_by_submodules(config: &Config) -> WorkspaceStateSettings {
    let rest = side_effects_cache_key_settings(config, agent_skills_settings(config));
    install_policy_settings(config, rest)
}

pub(crate) fn current_settings_with_catalogs(
    config: &Config,
    node_linker: NodeLinker,
    included: IncludedDependencies,
    supported_architectures: Option<&SupportedArchitectures>,
    catalogs: &Catalogs,
) -> WorkspaceStateSettings {
    let mut settings = current_settings(config, node_linker, included, supported_architectures);
    settings.catalogs = Some(catalogs_to_json(catalogs));
    settings
}

pub(crate) fn catalogs_cache_matches(
    recorded: Option<&serde_json::Value>,
    current: &Catalogs,
) -> bool {
    let recorded = recorded.cloned().map_or_else(empty_json_object, filter_null_object_values);
    let current = filter_null_object_values(catalogs_to_json(current));
    recorded == current
}

fn recorded_overrides(config: &Config) -> Option<std::collections::BTreeMap<String, String>> {
    config.overrides
        .as_ref()
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
}

#[cfg(test)]
mod tests;
