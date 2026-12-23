use super::{
    Config,
    EnvVar,
    EnvVarOs,
    ExplicitPaths,
    GetCurrentDir,
    GetHomeDir,
    LinkProbe,
    LoadWorkspaceYamlError,
    MachineSettings,
    TrustedSettings,
    WorkspaceSettings,
    auth_sources::note_declared_registries,
    collect_explicit_settings,
    collect_explicit_trusted_settings,
    default_pnpm_home_dir,
    loading::WorkspaceReleasePolicy,
    naming_cases::to_camel_case,
    resolve_configured_state_dir,
    workspace_yaml::read_workspace_document,
};
use std::{
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

impl Config {
    /// Apply the workspace layer and anchor paths to its location. A missing file
    /// is silent; read and parse errors propagate during workspace discovery.
    pub(super) fn apply_workspace_yaml<Sys>(
        &mut self,
        workspace_yaml: Option<(PathBuf, Option<WorkspaceSettings>)>,
        explicit: &mut ExplicitPaths,
        declared_registries: &mut crate::npmrc_auth::DeclaredRegistries,
        release_policy: WorkspaceReleasePolicy,
    ) -> Result<(), LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        let below_workspace = self.global_packages_build_policy();
        // Capture the "did yaml set this field" booleans *before*
        // applying yaml so the GVS derivation downstream can tell apart
        // user-pinned values from SmartDefault fallbacks. Without these
        // signals the derivation would always see populated values
        // (SmartDefault wrote them in) and would either always or never
        // re-point them, neither of which is correct.
        if let Some((base_dir, settings)) = workspace_yaml {
            let is_dlx = self.cli.command_target == crate::CommandTarget::Dlx;
            // Re-anchor the path-valued defaults to the workspace root
            // before applying settings. Without this, a `pacquet install`
            // run from a workspace subdirectory leaves
            // `modules_dir` / `install_state_dir` anchored at the CLI
            // `--dir` (the subdir), while the per-importer
            // [`SymlinkDirectDependencies`] writes are anchored at the
            // workspace root, producing two `node_modules` layouts
            // for the same install. pnpm v11 ties
            // `pnpmConfig.dir = lockfileDir` exactly so its defaults
            // resolve from the workspace root; we mirror that here.
            //
            // Applied *before* `settings.apply_to` so an explicit
            // `modulesDir` / `virtualStoreDir` in `pnpm-workspace.yaml`
            // still wins.
            //
            // `virtual_store_dir_explicit` guards the re-anchor for
            // `install_state_dir`, without it, a `virtualStoreDir`
            // already set in the global `config.yaml` would be
            // clobbered by the workspace-root default whenever the
            // workspace yaml itself leaves the field unset. `modules_dir`
            // needs no such guard because pnpm's `excludedPnpmKeys`
            // (and pacquet's `clear_workspace_only_fields`) keep it
            // out of the global-config surface, so it can only come
            // from workspace yaml or env vars, and env vars haven't
            // been applied yet at this point in the cascade.
            if !is_dlx {
                self.modules_dir = base_dir.join("node_modules");
                if !explicit.virtual_store_dir {
                    self.install_state_dir = base_dir.join("node_modules").join(".pnpm");
                }
            }
            // The workspace root is structural context (env-lockfile reads/
            // writes, pin persistence, and caller `catalog:` lookups for dlx),
            // not a "setting", set it whenever a workspace is discovered,
            // even on the `PNPM_CONFIG_WORKSPACE_DIR` path when the yaml file
            // is missing and `apply_to` (which also writes it) never runs.
            self.workspace_dir = Some(base_dir.clone());
            if !is_dlx {
                self.workspace_package_patterns = Some(
                    settings
                        .as_ref()
                        .and_then(|settings| settings.packages.clone())
                        .unwrap_or_else(|| vec![".".to_string()]),
                );
            }
            if let Some(settings) = settings {
                self.apply_workspace_settings::<Sys>(
                    settings,
                    &base_dir,
                    explicit,
                    declared_registries,
                    release_policy,
                )?;
            }
        }
        self.apply_global_packages_layer(below_workspace, explicit, declared_registries);
        Ok(())
    }

    /// The workspace manifest's own settings.
    pub(super) fn apply_workspace_settings<Sys>(
        &mut self,
        mut settings: WorkspaceSettings,
        base_dir: &Path,
        explicit: &mut ExplicitPaths,
        declared_registries: &mut crate::npmrc_auth::DeclaredRegistries,
        release_policy: WorkspaceReleasePolicy,
    ) -> Result<(), LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        let ignored_settings = if self.settings_read.skips_unreadable() {
            settings.substitute_env_untrusted_readable::<Sys>()
        } else {
            settings.substitute_env_untrusted::<Sys>()?
        };
        let is_dlx = self.cli.command_target == crate::CommandTarget::Dlx;
        let (mut settings, release_mirror) =
            if is_dlx { settings.into_dlx_local_settings() } else { (settings, None) };
        // Noted rather than assigned, so an `enableGlobalVirtualStore` /
        // `virtualStoreDir` set in the global `config.yaml` still counts as
        // "explicitly set" when the workspace yaml leaves it unset. Noted
        // after substitution, which may leave a setting out.
        explicit.note(&settings);
        self.npmrc_warnings.extend(ignored_settings);
        match release_policy {
            WorkspaceReleasePolicy::Apply => {}
            WorkspaceReleasePolicy::Ignore => settings.clear_self_update_policy(),
        }
        self.workspace_key_issues = settings.key_issues.clone();
        self.workspace_includes = settings.includes.take().map(Arc::new);
        self.resolve_workspace_skills(&mut settings);
        self.record_workspace_permission_selectors(&settings);
        note_declared_registries(declared_registries, &settings);
        collect_explicit_settings(&mut self.explicit_settings, &settings);
        settings.resolve_script_shell(base_dir);
        settings.apply_to(self, base_dir);
        if let Some(release_mirror) = release_mirror {
            self.node_download_mirrors.insert("release".to_string(), release_mirror);
        }
        if !is_dlx {
            self.finish_project_workspace_settings::<Sys>(base_dir)?;
        }
        Ok(())
    }

    fn resolve_workspace_skills(&self, settings: &mut WorkspaceSettings) {
        if settings.skills.is_some() && self.is_owned_by_config_dependency("skills") {
            settings.restrict_config_dependency_skills();
        }
        let Some(skills) = &mut settings.skills else { return };
        skills.gitignore = skills.gitignore.or(self.skills_gitignore);
        // A personal directory choice wins unless the project opts out.
        if let Some(global_dirs) = &self.skills_dirs
            && !skills.dirs.as_ref().is_some_and(Vec::is_empty)
        {
            skills.dirs = Some(global_dirs.clone());
        }
    }

    fn record_workspace_permission_selectors(&mut self, settings: &WorkspaceSettings) {
        if self.is_owned_by_config_dependency("allowBuilds") {
            return;
        }
        if let Some(builds) = &settings.allow_builds {
            self.workspace_permission_selectors.extend(
                builds
                    .iter()
                    .filter_map(|(key, value)| value.decided().map(|_| key.clone())),
            );
        }
        if let Some(permissions) = &settings.permissions {
            self.workspace_permission_selectors.extend(permissions.rules().keys().cloned());
        }
    }

    fn finish_project_workspace_settings<Sys: EnvVar + GetHomeDir>(
        &mut self,
        base_dir: &Path,
    ) -> Result<(), LoadWorkspaceYamlError> {
        if default_pnpm_home_dir::<Sys>().as_deref() == Some(base_dir) {
            self.apply_pnpm_home_global_shims::<Sys>(base_dir)?;
        }
        if let Some(overrides) = self.overrides.as_mut() {
            crate::override_version_references::resolve_version_references(overrides, base_dir)?;
        }
        Ok(())
    }

    /// A global command anchors its config at the pnpm home, whose
    /// `pnpm-workspace.yaml` the user owns, so `globalShims` is read from it.
    fn apply_pnpm_home_global_shims<Sys: EnvVar>(
        &mut self,
        pnpm_home: &Path,
    ) -> Result<(), LoadWorkspaceYamlError> {
        self.workspace_key_issues.refused.retain(|key| to_camel_case(key) != "globalShims");
        if let Some(global_shims) =
            MachineSettings::load_pnpm_home_global_shims::<Sys>(pnpm_home, self.settings_read)?
        {
            self.global_shims.apply(&global_shims);
        }
        Ok(())
    }

    /// Apply the global layer without changing the discovered workspace directory.
    /// Relative paths use `start_dir`, except `stateDir`: its global-shim trust
    /// records must resolve outside the project being considered for execution.
    /// Workspace-only keys are rejected by [`TrustedSettings::load_global`].
    pub(super) fn apply_global_settings<Sys>(
        &mut self,
        global_settings: Option<TrustedSettings>,
        explicit: &mut ExplicitPaths,
        declared_registries: &mut crate::npmrc_auth::DeclaredRegistries,
        default_state_dir: &std::path::Path,
        start_dir: &std::path::Path,
    ) where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        // `store_dir_explicit` carries the "did the user set `storeDir`
        // anywhere?" signal through the cascade. Tracked separately
        // from `virtual_store_dir_explicit` because the downstream
        // consumer is different, store_dir's late-stage cross-volume
        // resolution must fire only when the user has *not* pinned a
        // path. See [`crate::store_path::resolve_store_dir`].
        if let Some(mut global_settings) = global_settings {
            note_declared_registries(declared_registries, &global_settings.settings);
            explicit.note(&global_settings.settings);
            collect_explicit_trusted_settings(&mut self.explicit_settings, &global_settings);
            let configured_state_dir = global_settings.machine.state_dir.take();
            let saved_workspace_dir = self.workspace_dir.take();
            global_settings.expand_home_prefixes::<Sys>();
            let home = (self.cli.command_target == crate::CommandTarget::Dlx)
                .then(Sys::home_dir)
                .flatten();
            let global_base_dir = home.as_deref().unwrap_or(start_dir);
            global_settings.apply_to(self, global_base_dir);
            self.workspace_dir = saved_workspace_dir;
            if let Some(configured_state_dir) = configured_state_dir
                .as_deref()
                .filter(|value| !value.is_empty())
            {
                self.state_dir =
                    resolve_configured_state_dir(default_state_dir, configured_state_dir);
            }
        }
    }

    /// Find the workspace root and read its `pnpm-workspace.yaml`. One
    /// that cannot be read at all keeps only the root when
    /// [`Config::settings_read`] skips unreadable ones.
    pub(super) fn resolve_workspace_yaml<Sys>(
        &self,
        start_dir: &std::path::Path,
    ) -> Result<Option<(PathBuf, Option<WorkspaceSettings>)>, LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        let resolved = self.read_workspace_yaml::<Sys>(start_dir);
        self.skip_if_unreadable(resolved, || self.locate_workspace::<Sys>(start_dir))
    }

    fn read_workspace_yaml<Sys>(
        &self,
        start_dir: &std::path::Path,
    ) -> Result<Option<(PathBuf, Option<WorkspaceSettings>)>, LoadWorkspaceYamlError>
    where
        Sys: EnvVar + EnvVarOs + GetCurrentDir + GetHomeDir + LinkProbe,
    {
        // Resolve the workspace dir before reading the project `.npmrc`
        // so subdirectory invocations use the workspace-root config:
        // the workspace dir, falling back to the local prefix.
        //
        // `--ignore-workspace` stops the search outright, which is what
        // makes the flag mean "standalone project": with no workspace dir
        // there is no shared lockfile, no sibling projects, and no
        // `pnpm-workspace.yaml` settings layer. Only the flag reaches
        // this far; see [`Config::ignore_workspace`].
        let env_workspace_dir = pnpm_workspace::workspace_dir_from_env(Sys::var_os, || {
            Sys::vars_os().into_iter().map(|(name, _)| name)
        });
        let workspace_yaml = if self.ignore_workspace {
            None
        } else if self.limits_workspace_to_pnpm_home() {
            WorkspaceSettings::read_at(start_dir, self.settings_read)?
                .map(|settings| (start_dir.to_path_buf(), Some(settings)))
        } else if let Some(env_dir) = env_workspace_dir {
            Some(read_env_workspace_yaml::<Sys>(env_dir, self.settings_read)?)
        } else {
            WorkspaceSettings::find_and_read(start_dir, self.settings_read)?
                .map(|(path, settings)| {
                    let base_dir = path
                        .parent()
                        .unwrap_or(start_dir)
                        .to_path_buf();
                    (base_dir, Some(settings))
                })
                .filter(|(base_dir, settings)| {
                    workspace_includes_start_dir(base_dir, start_dir, settings.as_ref())
                })
        };
        Ok(workspace_yaml)
    }
}

/// Read the `pnpm-workspace.yaml` of the workspace dir an environment
/// variable names. A missing file is silent, but the workspace dir still
/// applies, because the user has said where the workspace lives.
fn read_env_workspace_yaml<Sys: EnvVar>(
    env_dir: PathBuf,
    settings_read: crate::SettingsRead,
) -> Result<(PathBuf, Option<WorkspaceSettings>), LoadWorkspaceYamlError> {
    let Some(document) = read_workspace_document(&env_dir)? else {
        return Ok((env_dir, None));
    };
    let settings = WorkspaceSettings::read_document(document, settings_read, |text, path| {
        WorkspaceSettings::read_valid_with::<Sys>(text, path)
    })?;
    Ok((env_dir, Some(settings)))
}

/// Does the workspace found above `start_dir` include a project there?
///
/// The rule and the reason for it are
/// [`pnpm_workspace::belongs_to_workspace`]'s. A glob that cannot be
/// compiled is left to the project enumeration that reports it, so a
/// malformed `packages:` entry keeps the workspace here rather than
/// silently turning the project standalone.
fn workspace_includes_start_dir(
    base_dir: &Path,
    start_dir: &Path,
    settings: Option<&WorkspaceSettings>,
) -> bool {
    let patterns = settings.and_then(|settings| settings.packages.as_deref());
    pnpm_workspace::belongs_to_workspace(base_dir, start_dir, patterns).unwrap_or(true)
}
