//! `globalPackagesConfig`: the settings of the global packages, kept in the global
//! `config.yaml` and applied only by the commands that act on them.

use crate::{
    CommandTarget,
    Config,
    EnvVar,
    ExplicitPaths,
    GLOBAL_CONFIG_YAML_FILENAME,
    GetHomeDir,
    WORKSPACE_MANIFEST_FILENAME,
    WorkspaceSettings,
    auth_sources::note_declared_registries,
    collect_explicit_settings,
    default_pnpm_home_dir,
};
use std::path::Path;

/// The settings `globalPackagesConfig` names that a global group install does not
/// apply. The group config drops them so that a caller's project cannot
/// reach the global install through them.
pub const GLOBAL_PACKAGES_UNSUPPORTED_KEYS: &[&str] =
    &["catalog", "catalogs", "overrides", "packageExtensions", "patchedDependencies"];

impl Config {
    /// Apply [`Config::global_packages_config`] when the command acts on the global
    /// packages, in the slot of the workspace layer, which such a command
    /// does not read; see [`Config::skips_workspace`]. Relative paths
    /// resolve against [`Config::dir`], as the rest of the global
    /// `config.yaml` does.
    pub(super) fn apply_global_packages_layer(
        &mut self,
        explicit: &mut ExplicitPaths,
        declared_registries: &mut crate::npmrc_auth::DeclaredRegistries,
    ) {
        if self.cli.command_target != CommandTarget::GlobalPackages {
            return;
        }
        let Some(settings) = self.global_packages_config.as_deref().cloned() else {
            return;
        };
        self.warn_about_unsupported_global_packages_keys(&settings);
        explicit.note(&settings);
        note_declared_registries(declared_registries, &settings);
        collect_explicit_settings(&mut self.explicit_settings, &settings);
        let bootstrap = &mut self.package_manager_bootstrap;
        settings.apply_proxy_to(&mut bootstrap.proxy, &mut bootstrap.proxy_keys);
        let saved_workspace_dir = self.workspace_dir.take();
        let base_dir = self.dir.clone();
        settings.apply_to(self, &base_dir);
        self.workspace_dir = saved_workspace_dir;
    }

    /// Warn that a `pnpm-workspace.yaml` in the pnpm home no longer applies
    /// to the global packages, so a setting such as `storeDir` the user kept
    /// there is not lost silently.
    pub(super) fn warn_about_pnpm_home_workspace_yaml<Sys: EnvVar + GetHomeDir>(
        &mut self,
        start_dir: &Path,
    ) {
        if self.cli.command_target != CommandTarget::GlobalPackages
            || default_pnpm_home_dir::<Sys>().as_deref() != Some(start_dir)
        {
            return;
        }
        let manifest = start_dir.join(WORKSPACE_MANIFEST_FILENAME);
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            return;
        };
        let config_file = match self.config_dir.as_deref() {
            Some(dir) => dir
                .join(GLOBAL_CONFIG_YAML_FILENAME)
                .display()
                .to_string(),
            None => GLOBAL_CONFIG_YAML_FILENAME.to_string(),
        };
        let ignored_keys = match top_level_keys(&text) {
            Some(keys) if !keys.is_empty() => format!(" It sets {}.", keys.join(", ")),
            _ => String::new(),
        };
        self.npmrc_warnings.push(format!(
            "{} is ignored.{ignored_keys} Move the settings of global packages under globalPackagesConfig in {config_file}, and machine settings such as storeDir to its top level.",
            manifest.display(),
        ));
    }

    fn warn_about_unsupported_global_packages_keys(&mut self, settings: &WorkspaceSettings) {
        let Ok(serde_json::Value::Object(set)) = serde_json::to_value(settings) else {
            return;
        };
        let ignored: Vec<&str> = GLOBAL_PACKAGES_UNSUPPORTED_KEYS
            .iter()
            .copied()
            .filter(|key| {
                set.get(*key)
                    .is_some_and(|value| !value.is_null())
            })
            .collect();
        if !ignored.is_empty() {
            self.npmrc_warnings.push(format!(
                "These globalPackagesConfig settings are not supported and are ignored: {}",
                ignored.join(", "),
            ));
        }
    }
}

/// The top-level keys of a YAML mapping, in file order, or `None` when
/// `text` is not one.
fn top_level_keys(text: &str) -> Option<Vec<String>> {
    let mapping =
        serde_saphyr::from_str::<indexmap::IndexMap<String, serde::de::IgnoredAny>>(text).ok()?;
    Some(mapping.into_keys().collect())
}
