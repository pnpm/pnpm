//! Reading the global `config.yaml`.

use super::{
    DroppedKeys,
    GLOBAL_CONFIG_YAML_FILENAME,
    LoadWorkspaceYamlError,
    MachineSettings,
    TrustedSettings,
    env::{
        expand_home_prefix,
        strip_home_prefix,
    },
    environment_values::has_env_placeholder,
    parse_settings,
    parse_settings_file,
    read_readable_settings,
    select_settings,
};
use crate::{
    Config,
    SettingsRead,
    api::GetHomeDir,
    known_settings::SCHEMA_DIRECTIVE_KEY,
};
use indexmap::IndexMap;
use pnpm_env_replace::SystemEnv;
use pnpm_network::{
    normalize_registry_url,
    redact_and_sanitize,
};
use serde::de::{
    DeserializeOwned,
    IgnoredAny,
};
use std::{
    fs,
    io::ErrorKind,
    path::Path,
};

impl TrustedSettings {
    /// Apply the default registry and the scope routes this file declares to
    /// the package-manager bootstrap's `config`, leaving `self` intact for the
    /// full config, which consumes it later.
    pub(crate) fn apply_registry_routes_to(&self, config: &mut Config) {
        let mut routes = super::WorkspaceSettings {
            registry: self.settings.registry.clone(),
            registries: self.settings.registries.clone(),
            ..super::WorkspaceSettings::default()
        };
        routes.apply_registry_declarations(config);
        if let Some(registry) = routes.registry {
            config.registry = normalize_registry_url(&registry).into_owned();
        }
    }

    /// Read the global config.yaml at `<config_dir>/config.yaml`, if
    /// present.
    ///
    /// This file uses the same parser as `pnpm-workspace.yaml`, but a
    /// key-filter pass
    /// ([`WorkspaceSettings::clear_workspace_only_fields`](super::WorkspaceSettings::clear_workspace_only_fields))
    /// drops workspace-only knobs (`nodeLinker`, `hoist`, `lockfile`, ...)
    /// so they cannot be set globally.
    ///
    /// The file is read once per half rather than through one
    /// `#[serde(flatten)]` struct: flattening buffers each value untyped,
    /// which loses the YAML scalar-to-string reading a setting like
    /// `tag: 1.0` depends on. The machine half is read only from a file that
    /// may name one of its settings.
    ///
    /// Returns `Ok(None)` when the file does not exist. Read or parse
    /// failures propagate.
    pub fn load_global(config_dir: &Path) -> Result<Option<Self>, LoadWorkspaceYamlError> {
        Self::load_global_reading(config_dir, SettingsRead::All)
    }

    /// [`Self::load_global`], reading the settings `settings_read` selects.
    pub fn load_global_reading(
        config_dir: &Path,
        settings_read: SettingsRead,
    ) -> Result<Option<Self>, LoadWorkspaceYamlError> {
        let path = config_dir.join(GLOBAL_CONFIG_YAML_FILENAME);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(LoadWorkspaceYamlError::ReadFile { path, source }),
        };
        let selected = select_settings(&text, settings_read);
        let mut settings = Self {
            settings: read_global(&selected, &path, settings_read)?,
            machine: if MachineSettings::may_be_named_in(&selected) {
                read_global(&selected, &path, settings_read)?
            } else {
                MachineSettings::default()
            },
        };
        let sections = std::iter::once(&mut settings.settings)
            .chain(settings.machine.global_packages_config.as_deref_mut());
        for section in sections {
            if settings_read.skips_unreadable() {
                section.drop_invalid_sections();
            } else {
                section.validate_all_sections()?;
            }
        }
        settings.settings.clear_workspace_only_fields();
        settings.warn_about_dropped_keys(&text, &path);
        Ok(Some(settings))
    }

    /// Reject a relative `storeDir`, which commands would otherwise resolve
    /// against different directories. An absolute path passes, and so does a
    /// `~/` path when there is a home directory to expand it to.
    ///
    /// Call this after environment substitution, which can make the value
    /// absolute. When `settings_read` skips unreadable settings, a relative
    /// `storeDir` is left out instead.
    pub(crate) fn reject_relative_store_dir<Sys: GetHomeDir>(
        &mut self,
        config_dir: &Path,
        settings_read: SettingsRead,
    ) -> Result<(), LoadWorkspaceYamlError> {
        let Some(store_dir) = self.settings.store_dir.as_deref() else { return Ok(()) };
        let expanded = expand_home_prefix::<Sys>(store_dir);
        if Path::new(expanded.as_deref().unwrap_or(store_dir)).is_absolute() {
            return Ok(());
        }
        if settings_read.skips_unreadable() {
            self.settings.store_dir = None;
            return Ok(());
        }
        Err(LoadWorkspaceYamlError::RelativeGlobalStoreDir {
            path: config_dir.join(GLOBAL_CONFIG_YAML_FILENAME),
            store_dir: store_dir.to_owned(),
        })
    }

    /// Warn about the keys of the global `config.yaml` that never reach the
    /// settings, in the messages pnpm emits for that file.
    ///
    /// What survived is read back off `self` rather than off a second list of
    /// key names, which would drift from the structs: a key serde did not
    /// recognize is absent from the serialized settings, and one
    /// [`crate::WorkspaceSettings::clear_workspace_only_fields`] zeroed is null there.
    ///
    /// A dropped camelCase key pnpm's `isConfigFileKey` accepts stays silent:
    /// pnpm honors it in this file, so the fix is to honor it too, and until
    /// then a warning would diverge from pnpm's output on the same file.
    fn warn_about_dropped_keys(&self, text: &str, path: &Path) {
        let Ok(document) = serde_saphyr::from_str::<IndexMap<String, Option<IgnoredAny>>>(text)
        else {
            return;
        };
        let Ok(serde_json::Value::Object(kept)) = self.to_json() else {
            return;
        };

        let mut dropped = DroppedKeys::default();
        for key in document
            .iter()
            .filter(|(_, value)| value.is_some())
            .map(|(key, _)| key)
        {
            if key == SCHEMA_DIRECTIVE_KEY
                || matches!(kept.get(key), Some(value) if !value.is_null())
            {
                continue;
            }
            // The key comes from a file the machine's user controls, but the
            // same rendering serves the project file, so it is sanitized here
            // too rather than only where it must be.
            dropped.classify(&redact_and_sanitize(key));
        }
        dropped.warn(path);
    }
}

fn read_global<Settings: DeserializeOwned + Default>(
    text: &str,
    path: &Path,
    settings_read: SettingsRead,
) -> Result<Settings, LoadWorkspaceYamlError> {
    if !settings_read.skips_unreadable() {
        return parse_settings_file::<SystemEnv, Settings>(text, path);
    }
    read_readable_settings(text, parse_settings::<SystemEnv, Settings>)
        .map_err(|source| LoadWorkspaceYamlError::ParseYaml { path: path.to_path_buf(), source })
}

/// Whether `pnpm config set` may write `store_dir` as the global `storeDir`:
/// an absolute path or a `~/` path. A value with a `${VAR}` placeholder passes
/// too: the load checks what it expands to.
#[must_use]
pub fn is_writable_global_store_dir(store_dir: &str) -> bool {
    has_env_placeholder(store_dir)
        || Path::new(store_dir).is_absolute()
        || strip_home_prefix(store_dir).is_some()
}
