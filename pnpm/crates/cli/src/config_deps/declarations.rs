//! Add and update the config dependencies `pnpm-workspace.yaml` declares.

use super::resolve_and_install;
use miette::{
    Context,
    IntoDiagnostic,
    Result,
};
use pnpm_config::Config;
use pnpm_env_installer::ConfigDepUpdates;
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::Reporter;
use pnpm_resolving_resolver_base::UpdateBehavior;
use pnpm_workspace_state::ConfigDependency;
use std::{
    collections::BTreeMap,
    path::Path,
};

/// Add config dependencies: resolve + install them (merged with any
/// already-declared config deps), then write the specifiers they are saved
/// with into `pnpm-workspace.yaml`'s `configDependencies` block. Backs
/// `pnpm add --config`.
pub async fn add_config_dependencies<Reporter: self::Reporter>(
    config: &Config,
    root_dir: &Path,
    added: &BTreeMap<String, String>,
    range_spec_style: RangeSpecStyle,
) -> Result<()> {
    let declared = config.config_dependencies.clone().unwrap_or_default();
    let updates = ConfigDepUpdates {
        prev_specifiers: added
            .keys()
            .map(|name| (name.clone(), declared_specifier(&declared, name)))
            .collect(),
        behavior: UpdateBehavior::Off,
        range_spec_style,
    };
    let mut config_dependencies = declared;
    for (name, specifier) in added {
        config_dependencies.insert(
            name.clone(),
            ConfigDependency::VersionWithIntegrity(specifier.clone()),
        );
    }

    let saved = resolve_and_install::<Reporter>(
        config,
        &config_dependencies,
        root_dir,
        false,
        &updates,
        pnpm_env_installer::ConfigDepsInstallMode::Reconcile,
    )
    .await?;
    // An integrity-pinned specifier is recorded as written.
    let specifiers = added
        .iter()
        .map(|(name, specifier)| {
            (
                name.as_str(),
                saved
                    .get(name)
                    .unwrap_or(specifier)
                    .as_str(),
            )
        });
    record_config_dependencies(root_dir, specifiers)?;
    hint_added_config_dependencies::<Reporter>(root_dir, added);
    Ok(())
}

/// Resolve the config dependencies in `updates` again and save the
/// specifiers they resolve to, in `pnpm-workspace.yaml` and in `config`.
/// Backs `pnpm update`.
pub async fn update_config_dependencies<Reporter: self::Reporter>(
    config: &mut Config,
    root_dir: &Path,
    updates: &ConfigDepUpdates,
) -> Result<()> {
    let Some(config_dependencies) = config.config_dependencies.clone() else {
        return Ok(());
    };
    if updates.prev_specifiers.is_empty() {
        return Ok(());
    }
    let saved = resolve_and_install::<Reporter>(
        config,
        &config_dependencies,
        root_dir,
        false,
        updates,
        pnpm_env_installer::ConfigDepsInstallMode::Reconcile,
    )
    .await?;
    // `root_dir` follows `lockfile-dir`; the declarations live beside the
    // workspace manifest.
    record_config_dependencies(
        config.workspace_dir.as_deref().unwrap_or(root_dir),
        saved
            .iter()
            .map(|(name, specifier)| (name.as_str(), specifier.as_str())),
    )?;
    let declared = config.config_dependencies.get_or_insert_default();
    for (name, specifier) in saved {
        declared.insert(name, ConfigDependency::VersionWithIntegrity(specifier));
    }
    Ok(())
}

/// The specifier `pnpm-workspace.yaml` declares for `name`, if it declares
/// one an update can start from.
pub(crate) fn declared_specifier(
    declared: &BTreeMap<String, ConfigDependency>,
    name: &str,
) -> Option<String> {
    match declared.get(name)? {
        ConfigDependency::VersionWithIntegrity(specifier) if !specifier.contains('+') => {
            Some(specifier.clone())
        }
        _ => None,
    }
}

fn hint_added_config_dependencies<Reporter: self::Reporter>(
    root_dir: &Path,
    added: &BTreeMap<String, String>,
) {
    for name in added.keys() {
        if let Some((entry, keys)) = read_config_dependency_keys(root_dir, name) {
            let quoted_name =
                if name.starts_with('@') { format!("'{name}'") } else { name.clone() };
            let sanitized_entry = sanitize_log_text(&entry);
            let sanitized_keys: Vec<String> = keys
                .iter()
                .map(|k| sanitize_log_text(k))
                .collect();
            Reporter::emit(&pnpm_reporter::LogEvent::Global(pnpm_reporter::GlobalLog {
                level: pnpm_reporter::LogLevel::Info,
                message: format!(
                    "Config dependency \"{name}\" provides settings in \"{sanitized_entry}\". To enable them, add to pnpm-workspace.yaml:\ninclude:\n  {quoted_name}: [{}]",
                    sanitized_keys.join(", "),
                ),
            }));
        }
    }
}

fn sanitize_log_text(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .collect()
}

fn read_config_dependency_keys(root_dir: &Path, name: &str) -> Option<(String, Vec<String>)> {
    let (entry, yaml_text) = pnpm_workspace::read_validated_config_entry(root_dir, name)?;
    let mapping =
        serde_saphyr::from_str::<Option<indexmap::IndexMap<String, serde_json::Value>>>(&yaml_text)
            .ok()??;
    let mut keys = Vec::new();
    for (key, value) in &mapping {
        if key == "$schema" {
            continue;
        }
        keys.push(key.clone());
        collect_option_selectors(key, value, &mut keys);
    }
    (!keys.is_empty()).then_some((entry, keys))
}

fn collect_option_selectors(key: &str, value: &serde_json::Value, keys: &mut Vec<String>) {
    let Some(map) = value.as_object() else {
        return;
    };
    let (marker, fields): (_, &[&str]) = match key {
        "patchedDependencies" | "overrides" | "permissions" => ("rules", &["unused"]),
        "catalog" => ("entries", &["unused", "mode", "defaultSaveTarget"]),
        _ => return,
    };
    if !map.get(marker).is_some_and(serde_json::Value::is_object) {
        return;
    }
    for &field in fields {
        if map.contains_key(field) {
            keys.push(format!("{key}.{field}"));
        }
    }
}

fn record_config_dependencies<'a>(
    root_dir: &Path,
    specifiers: impl Iterator<Item = (&'a str, &'a str)>,
) -> Result<()> {
    pnpm_workspace_manifest_writer::set_config_dependencies(root_dir, specifiers)
        .into_diagnostic()
        .wrap_err("recording the config dependencies in pnpm-workspace.yaml")
}
