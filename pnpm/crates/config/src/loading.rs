use super::{
    Config,
    EnvVar,
    EnvVarOs,
    ExplicitPaths,
    GetCurrentDir,
    GetHomeDir,
    LinkProbe,
    LoadWorkspaceYamlError,
    TrustedSettings,
    WorkspaceSettings,
    auth_sources::{
        AuthSources,
        note_declared_registries,
    },
    build_package_manager_bootstrap,
    collect_explicit_trusted_settings,
    default_config_dir,
    default_state_dir,
    ensure_windows_dir_envs,
    resolve_configured_state_dir,
};
use crate::npmrc_auth::NpmrcAuth;
use std::path::Path;

/// A failed [`Config::current_keeping_warnings`].
#[derive(Debug)]
pub struct ConfigLoadFailure {
    pub error: LoadWorkspaceYamlError,
    /// The `.npmrc` warnings collected before the load failed.
    pub warnings: Vec<String>,
}

/// Whether the project's `pnpm-workspace.yaml` contributes the release
/// policies that [`WorkspaceSettings::clear_self_update_policy`] removes.
#[derive(Debug, Clone, Copy)]
pub(super) enum WorkspaceReleasePolicy {
    /// The workspace file's policies apply, as for any command.
    Apply,
    /// The workspace file's policies are left out, for `self-update`.
    Ignore,
}

impl Config {
    /// Load the merged configuration for a CLI run.
    ///
    /// Config sources (low → high precedence): `SmartDefault`, the supported
    /// `.npmrc` subset (cwd, falling back to home), global `config.yaml`,
    /// project `pnpm-workspace.yaml`, `PNPM_CONFIG_*` env, then
    /// [`CliLayer::setting_values`](crate::CliLayer::setting_values), then
    /// the [`CliLayer`](crate::CliLayer) registry routes.
    ///
    /// Other `.npmrc` entries (project-structural settings like
    /// `storeDir`, `lockfile` and `hoist-pattern`) are silently
    /// ignored here. Those must come from `pnpm-workspace.yaml` or CLI
    /// flags, matching pnpm 11.
    ///
    /// Returns [`LoadWorkspaceYamlError`] when an existing
    /// `pnpm-workspace.yaml` cannot be read or parsed. A missing file is not
    /// an error.
    pub fn current<Sys>(self, start_dir: &std::path::Path) -> Result<Self, LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        self.current_inner::<Sys>(start_dir, WorkspaceReleasePolicy::Apply)
            .map_err(|failure| failure.error)
    }

    /// Like [`Config::current`], but a failure keeps the `.npmrc` warnings
    /// the load collected before it, so the caller can still print them.
    pub fn current_keeping_warnings<Sys>(
        self,
        start_dir: &std::path::Path,
    ) -> Result<Self, ConfigLoadFailure>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        self.current_inner::<Sys>(start_dir, WorkspaceReleasePolicy::Apply)
    }

    /// Like [`Config::current`], but the project `pnpm-workspace.yaml` does
    /// not contribute the `minimumReleaseAge` / `trustPolicy` policies; see
    /// [`WorkspaceSettings::clear_self_update_policy`].
    pub fn current_for_self_update<Sys>(
        self,
        start_dir: &std::path::Path,
    ) -> Result<Self, LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        self.current_inner::<Sys>(start_dir, WorkspaceReleasePolicy::Ignore)
            .map_err(|failure| failure.error)
    }

    /// [`Config::apply_workspace_yaml`], leaving out all of the workspace
    /// file's settings when [`Config::settings_read`] skips unreadable ones and
    /// they fail to apply. The workspace root still applies.
    fn apply_workspace_yaml_unless_unreadable<Sys>(
        &mut self,
        workspace_yaml: Option<(std::path::PathBuf, Option<WorkspaceSettings>)>,
        explicit: &mut ExplicitPaths,
        declared_registries: &mut crate::npmrc_auth::DeclaredRegistries,
        release_policy: WorkspaceReleasePolicy,
    ) -> Result<(), LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        if !self.settings_read.skips_unreadable() {
            return self.apply_workspace_yaml::<Sys>(
                workspace_yaml,
                explicit,
                declared_registries,
                release_policy,
            );
        }
        // Whole or not at all: a failure partway through must not leave the
        // settings applied before it in force.
        let before = (self.clone(), *explicit, declared_registries.clone());
        let workspace_dir = workspace_yaml.as_ref().map(|(dir, _)| dir.clone());
        let applied = self.apply_workspace_yaml::<Sys>(
            workspace_yaml,
            explicit,
            declared_registries,
            release_policy,
        );
        if applied.is_ok() {
            return applied;
        }
        (*self, *explicit, *declared_registries) = before;
        self.apply_workspace_yaml::<Sys>(
            workspace_dir.map(|dir| (dir, None)),
            explicit,
            declared_registries,
            release_policy,
        )
    }

    /// `result`, or `fallback`'s value in its place when
    /// [`Config::settings_read`] leaves out the source that failed.
    pub(super) fn skip_if_unreadable<Value>(
        &self,
        result: Result<Value, LoadWorkspaceYamlError>,
        fallback: impl FnOnce() -> Value,
    ) -> Result<Value, LoadWorkspaceYamlError> {
        match result {
            Err(_) if self.settings_read.skips_unreadable() => Ok(fallback()),
            result => result,
        }
    }

    // Global commands must not take settings from a caller project's
    // workspace, including one named by `PNPM_CONFIG_WORKSPACE_DIR`: a
    // project could otherwise redirect the user's registry and build policy.
    pub(super) fn limits_workspace_to_pnpm_home(&self) -> bool {
        self.cli.command_target == crate::CommandTarget::GlobalPackages
    }

    /// The workspace root the directory tree places, without reading its
    /// `pnpm-workspace.yaml`, for one this pnpm cannot read at all.
    pub(super) fn locate_workspace<Sys: EnvVarOs>(
        &self,
        start_dir: &std::path::Path,
    ) -> Option<(std::path::PathBuf, Option<WorkspaceSettings>)> {
        if self.ignore_workspace {
            return None;
        }
        if self.limits_workspace_to_pnpm_home() {
            return start_dir
                .join(crate::workspace_yaml::WORKSPACE_MANIFEST_FILENAME)
                .is_file()
                .then(|| (start_dir.to_path_buf(), None));
        }
        pnpm_workspace::workspace_dir_from_env(Sys::var_os, || {
            Sys::vars_os().into_iter().map(|(name, _)| name)
        })
        .or_else(|| {
            crate::workspace_yaml::find_workspace_manifest(start_dir)
                .and_then(|manifest| manifest.parent().map(Path::to_path_buf))
        })
        .map(|dir| (dir, None))
    }

    pub(super) fn current_inner<Sys>(
        mut self,
        start_dir: &std::path::Path,
        release_policy: WorkspaceReleasePolicy,
    ) -> Result<Self, ConfigLoadFailure>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        match self.load_sources::<Sys>(start_dir, release_policy) {
            Ok(()) => Ok(self),
            Err(error) => Err(ConfigLoadFailure { error, warnings: self.npmrc_warnings }),
        }
    }

    fn load_sources<Sys>(
        &mut self,
        start_dir: &std::path::Path,
        release_policy: WorkspaceReleasePolicy,
    ) -> Result<(), LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        let (default_state_dir, global_config_dir) = self.prepare_default_dirs::<Sys>(start_dir)?;
        let global_settings = self.load_global_settings::<Sys>()?;

        // Captured here, before any later layer can flip the boolean:
        // only the CLI-seeded value suppresses the search.
        self.workspace_search_skipped = self.ignore_workspace;
        let workspace_yaml = self.resolve_workspace_yaml::<Sys>(start_dir)?;

        let AuthSources { mut npmrc_auth, trusted_auth } = self.read_auth_sources::<Sys>(
            start_dir,
            workspace_yaml.as_ref(),
            global_settings.as_ref(),
            global_config_dir.as_deref(),
        )?;

        self.apply_bootstrap_settings::<Sys>(trusted_auth, global_settings.as_ref())?;

        // Collected as each file is applied, since applying it is what makes
        // a declared route indistinguishable by value from a resolved one.
        let mut declared_registries = crate::npmrc_auth::DeclaredRegistries::default();
        self.apply_npmrc_settings::<Sys>(&mut npmrc_auth, &mut declared_registries);

        // The "did the user pin this path?" signals, threaded through every
        // layer so the derivations below can tell a pinned value from a
        // `SmartDefault` fallback.
        let mut explicit = ExplicitPaths::default();
        self.apply_global_settings::<Sys>(
            global_settings,
            &mut explicit,
            &mut declared_registries,
            &default_state_dir,
            start_dir,
        );

        *self.boot_inherited = crate::BootConfig::capture(self);
        self.apply_workspace_yaml_unless_unreadable::<Sys>(
            workspace_yaml,
            &mut explicit,
            &mut declared_registries,
            release_policy,
        )?;

        self.apply_override_and_derived_layers::<Sys>(
            &mut npmrc_auth,
            explicit,
            declared_registries,
            &default_state_dir,
            start_dir,
        )
    }

    fn prepare_default_dirs<Sys>(
        &mut self,
        start_dir: &Path,
    ) -> Result<(std::path::PathBuf, Option<std::path::PathBuf>), LoadWorkspaceYamlError>
    where
        Sys: EnvVar + GetHomeDir,
    {
        ensure_windows_dir_envs::<Sys>().map_err(LoadWorkspaceYamlError::UnexpandedEnvInPath)?;
        let default_state_dir = default_state_dir::<Sys>().unwrap_or_default();
        self.state_dir.clone_from(&default_state_dir);
        self.anchor_default_module_dirs(start_dir);

        // The global `config.yaml` is loaded up front: its `npmrcAuthFile`
        // participates in the user-level path resolution below, and its
        // directory is where `auth.ini` lives.
        let global_config_dir = self.config_dir.clone().or_else(default_config_dir::<Sys>);
        self.config_dir.clone_from(&global_config_dir);
        Ok((default_state_dir, global_config_dir))
    }

    fn apply_override_and_derived_layers<Sys>(
        &mut self,
        npmrc_auth: &mut NpmrcAuth,
        mut explicit: ExplicitPaths,
        mut declared_registries: crate::npmrc_auth::DeclaredRegistries,
        default_state_dir: &Path,
        start_dir: &Path,
    ) -> Result<(), LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        // Apply `_auth` routes after workspace yaml (so they win over
        // repo-controlled registries) but before `PNPM_CONFIG_*` (so an
        // explicit `pnpm_config_registry` / `--registry` still wins),
        // pnpm's "CLI > _auth > yaml" precedence.
        let inferred_file_routes = npmrc_auth.apply_json_env_registries(self, &declared_registries);
        self.apply_env_settings::<Sys>(
            &mut explicit,
            &mut declared_registries,
            default_state_dir,
            start_dir,
        );
        self.apply_cli_setting_values(
            &mut explicit,
            &mut declared_registries,
            default_state_dir,
            start_dir,
        );
        self.apply_cli_registries();
        self.note_cli_declared_registries(&mut declared_registries);
        inferred_file_routes.warn_effective(self, &declared_registries);
        self.apply_store_derivations::<Sys>(explicit, npmrc_auth, start_dir)?;
        self.apply_layout_derivations::<Sys>();
        Ok(())
    }

    /// Anchor module defaults to the requested directory, which may differ from the process cwd.
    pub(super) fn anchor_default_module_dirs(&mut self, start_dir: &std::path::Path) {
        self.dir = start_dir.to_path_buf();
        self.modules_dir = start_dir.join("node_modules");
        self.install_state_dir = self.modules_dir.join(".pnpm");
    }

    pub(super) fn apply_bootstrap_settings<Sys: EnvVar>(
        &mut self,
        trusted_auth: NpmrcAuth,
        global_settings: Option<&TrustedSettings>,
    ) -> Result<(), LoadWorkspaceYamlError> {
        // Not left out when unreadable: an empty bootstrap would download the
        // pinned pnpm from the public registry, past the machine's mirror and
        // credentials.
        self.package_manager_bootstrap = build_package_manager_bootstrap::<Sys>(trusted_auth)?;
        if let Some(global_settings) = global_settings {
            let bootstrap = &mut self.package_manager_bootstrap;
            global_settings.settings.apply_proxy_to(
                &mut bootstrap.proxy,
                &mut bootstrap.proxy_keys,
            );
            global_settings.settings.apply_tls_to(&mut bootstrap.tls);
        }
        Ok(())
    }

    pub(super) fn apply_npmrc_settings<Sys: EnvVar>(
        &mut self,
        npmrc_auth: &mut NpmrcAuth,
        declared_registries: &mut crate::npmrc_auth::DeclaredRegistries,
    ) {
        npmrc_auth.apply_registry_and_warn(self, declared_registries);
        // Proxy cascade fires unconditionally (even when no `.npmrc`
        // is found) because the env-var fallback is a normalization step
        // on the resolved config, not a function of `.npmrc` presence.
        npmrc_auth.proxy.apply_proxy_cascade::<Sys>(self);
        // pnpm does not honor Node's TLS env vars (`NODE_EXTRA_CA_CERTS`,
        // `NODE_TLS_REJECT_UNAUTHORIZED`, etc.) for these keys
        // (Node's runtime does, but pnpm's reader does not).
        npmrc_auth.tls.apply_tls_and_local_address(self);
    }

    /// The global `config.yaml`, or none in its place when it cannot be
    /// read at all and [`Config::settings_read`] skips unreadable ones.
    pub(super) fn load_global_settings<Sys: EnvVar>(
        &self,
    ) -> Result<Option<TrustedSettings>, LoadWorkspaceYamlError> {
        self.skip_if_unreadable(self.read_global_settings::<Sys>(), || None)
    }

    fn read_global_settings<Sys: EnvVar>(
        &self,
    ) -> Result<Option<TrustedSettings>, LoadWorkspaceYamlError> {
        let mut global_settings = self.config_dir
            .as_deref()
            .map(|dir| TrustedSettings::load_global_reading(dir, self.settings_read))
            .transpose()?
            .flatten();
        if let Some(global_settings) = global_settings.as_mut() {
            if self.settings_read.skips_unreadable() {
                global_settings.substitute_env_trusted_readable::<Sys>();
            } else {
                global_settings.substitute_env_trusted::<Sys>()?;
            }
        }

        Ok(global_settings)
    }

    /// Apply `PNPM_CONFIG_*` env vars *after* `pnpm-workspace.yaml`:
    /// env vars override yaml.
    ///
    /// `workspace_dir` save/restore is the same trick used for the
    /// global config above, `apply_to` would otherwise clobber
    /// `workspace_dir` with `start_dir`, hiding the workspace yaml's
    /// location (or, if there was no yaml, setting it to a value
    /// that doesn't actually correspond to a discovered workspace).
    pub(super) fn apply_env_settings<Sys>(
        &mut self,
        explicit: &mut ExplicitPaths,
        declared_registries: &mut crate::npmrc_auth::DeclaredRegistries,
        default_state_dir: &Path,
        start_dir: &Path,
    ) where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        let mut env_settings = TrustedSettings::from_pnpm_config_env::<Sys>();
        explicit.note(&env_settings.settings);
        self.boot_overrides.overlay(&env_settings.settings);
        let allow_builds_override = env_settings.settings.allow_builds.is_some();
        env_settings.substitute_env_trusted_lossy::<Sys>();
        note_declared_registries(declared_registries, &env_settings.settings);
        // `PNPM_CONFIG_REGISTRY` comes from the environment, not the
        // repository, so it overrides the bootstrap default registry too.
        let env_registry_override = env_settings.settings.registry.clone();
        collect_explicit_trusted_settings(&mut self.explicit_settings, &env_settings);
        let configured_state_dir = env_settings.machine.state_dir.take();
        let bootstrap = &mut self.package_manager_bootstrap;
        env_settings.settings.apply_proxy_to(&mut bootstrap.proxy, &mut bootstrap.proxy_keys);
        env_settings.settings.apply_tls_to(&mut bootstrap.tls);
        let saved_workspace_dir = self.workspace_dir.clone();
        env_settings.expand_home_prefixes::<Sys>();
        env_settings.keep_omitted_side_effects_cache_gates();
        env_settings.apply_to(self, start_dir);
        self.workspace_dir = saved_workspace_dir;
        self.allow_builds_override |= allow_builds_override;
        self.apply_remote_side_effects_cache_env::<Sys>();
        self.apply_remote_cache_env::<Sys>();
        if let Some(configured_state_dir) = configured_state_dir
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            self.state_dir = resolve_configured_state_dir(default_state_dir, configured_state_dir);
        }
        if let Some(registry) = env_registry_override {
            let normalized = pnpm_network::normalize_registry_url(&registry).into_owned();
            self.registries_by_scope.insert("default".to_string(), normalized.clone());
            self.package_manager_bootstrap.registry.clone_from(&normalized);
            self.package_manager_bootstrap.registries.insert("default".to_string(), normalized);
        }
    }

    /// Layer [`CliLayer::setting_values`](crate::CliLayer::setting_values)
    /// over every other source, before the derivations that read the final
    /// settings run.
    fn apply_cli_setting_values(
        &mut self,
        explicit: &mut ExplicitPaths,
        declared_registries: &mut crate::npmrc_auth::DeclaredRegistries,
        default_state_dir: &Path,
        start_dir: &Path,
    ) {
        if self.cli.setting_values.is_empty() {
            return;
        }
        let mut settings = TrustedSettings::from_string_values(&self.cli.setting_values);
        // A partial trustPolicy mapping only protects its own fields from updateConfig.
        for (key, present) in [
            ("trustPolicy", settings.settings.trust_policy.is_some()),
            ("trustPolicyExclude", settings.settings.trust_policy_exclude.is_some()),
            ("trustPolicyIgnoreAfter", settings.settings.trust_policy_ignore_after.is_some()),
            ("trustPolicyExcludePrune", settings.settings.trust_policy_exclude_prune.is_some()),
        ] {
            if present {
                self.cli_settings.insert(key.to_owned());
            }
        }
        explicit.note(&settings.settings);
        note_declared_registries(declared_registries, &settings.settings);
        self.boot_overrides.overlay(&settings.settings);
        let allow_builds_override = settings.settings.allow_builds.is_some();
        collect_explicit_trusted_settings(&mut self.explicit_settings, &settings);
        if let Some(configured_state_dir) = settings.machine.state_dir.take() {
            self.state_dir = resolve_configured_state_dir(default_state_dir, &configured_state_dir);
        }
        let bootstrap = &mut self.package_manager_bootstrap;
        settings.settings.apply_proxy_to(&mut bootstrap.proxy, &mut bootstrap.proxy_keys);
        settings.settings.apply_tls_to(&mut bootstrap.tls);
        let saved_workspace_dir = self.workspace_dir.clone();
        settings.apply_to(self, start_dir);
        self.workspace_dir = saved_workspace_dir;
        self.allow_builds_override |= allow_builds_override;
    }

    fn note_cli_declared_registries(
        &self,
        declared_registries: &mut crate::npmrc_auth::DeclaredRegistries,
    ) {
        declared_registries.registry |= self.cli.registry.is_some();
        declared_registries.scopes.extend(self.cli.scoped_registries.keys().cloned());
    }
}
