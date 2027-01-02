//! Reading the global `config.yaml`.

use super::{
    DroppedKeys,
    GLOBAL_CONFIG_YAML_FILENAME,
    LoadWorkspaceYamlError,
    MachineSettings,
    TrustedSettings,
    parse_settings,
    parse_settings_file,
    read_readable_settings,
    select_settings,
};
use crate::{
    SettingsRead,
    config_types::is_config_file_key,
    known_settings::SCHEMA_DIRECTIVE_KEY,
    naming_cases::to_kebab_case,
};
use indexmap::IndexMap;
use pnpm_env_replace::SystemEnv;
use pnpm_network::redact_and_sanitize;
use pnpm_workspace::{
    LOCKFILE_FIELD_ALIASES,
    SCRIPTS_FIELD_ALIASES,
};
use serde::{
    Deserialize,
    de::{
        DeserializeOwned,
        IgnoredAny,
    },
};
use std::{
    fs,
    io::ErrorKind,
    path::Path,
};

impl TrustedSettings {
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

    /// Warn about the keys of the global `config.yaml` that never reach the
    /// settings, in the messages pnpm emits for that file.
    ///
    /// What survived is read back off `self` rather than off a second list of
    /// key names, which would drift from the structs: a key serde did not
    /// recognize is absent from the serialized settings, and one
    /// [`crate::WorkspaceSettings::clear_workspace_only_fields`] zeroed is null there.
    /// A grouped section counts as kept only when it supplied a field whose
    /// flat setting survived.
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
            if key == "scripts" {
                dropped.movable.extend(project_only_scripts_fields(text));
                continue;
            }
            if key == SCHEMA_DIRECTIVE_KEY || key_survived(key, text, &kept) {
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

#[derive(Deserialize)]
struct RawScriptsDocument {
    scripts: Option<serde_json::Value>,
}

/// The fields `text` sets under `scripts` whose flat setting only a project
/// file can carry, quoted for the warning.
fn project_only_scripts_fields(text: &str) -> Vec<String> {
    let Some(section) = serde_saphyr::from_str::<RawScriptsDocument>(text)
        .ok()
        .and_then(|document| document.scripts)
    else {
        return Vec::new();
    };
    SCRIPTS_FIELD_ALIASES
        .iter()
        .filter(|(_, alias)| !is_config_file_key(&to_kebab_case(alias)))
        .filter(|(path, _)| grouped_field_defined(&section, path))
        .map(|(path, _)| format!(r#""scripts.{}""#, path.join(".")))
        .collect()
}

#[derive(Deserialize)]
struct RawLockfileDocument {
    lockfile: Option<serde_json::Value>,
}

fn key_survived(key: &str, text: &str, kept: &serde_json::Map<String, serde_json::Value>) -> bool {
    if matches!(kept.get(key), Some(value) if !value.is_null()) {
        return true;
    }
    if key != "lockfile" {
        return false;
    }
    let Some(section) = serde_saphyr::from_str::<RawLockfileDocument>(text)
        .ok()
        .and_then(|document| document.lockfile)
    else {
        return false;
    };
    LOCKFILE_FIELD_ALIASES
        .iter()
        .any(|(path, alias)| {
            matches!(kept.get(*alias), Some(value) if !value.is_null())
                && grouped_field_defined(&section, path)
        })
}

fn grouped_field_defined(section: &serde_json::Value, path: &[&str]) -> bool {
    let mut value = section;
    for field in path {
        match value.get(*field) {
            Some(nested) => value = nested,
            None => return *field == "enabled" && !value.is_object() && !value.is_null(),
        }
    }
    !value.is_null()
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
