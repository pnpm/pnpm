use super::apply::apply_hook_delta;
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
};
use pnpm_config::{
    Config,
    Host,
    SECTIONS_SET_BY_MEMBER,
    TrustedSettings,
    WorkspaceSettings,
};
use pnpm_workspace::{
    PackageEntry,
    WorkspaceIncludes,
};
use serde_json::Value;
use std::{
    path::Path,
    sync::Arc,
};

/// Apply the settings of the config dependencies the workspace manifest
/// includes, now that they are installed.
///
/// Config loading reads the entries of the config dependencies already
/// installed. One installed or changed since is applied here, below the
/// settings the environment and the command line give. A command that
/// installs config dependencies fails rather than run without the settings
/// of one it could not load.
pub fn apply_config_dependency_settings(config: &mut Config) -> Result<()> {
    let Some(loaded) = config.workspace_includes.clone() else {
        return Ok(());
    };
    let Some(workspace_dir) = config.workspace_dir.clone() else {
        return Ok(());
    };
    if loaded.packages().next().is_none() {
        return Ok(());
    }
    let document = pnpm_workspace::read_workspace_manifest_document(&workspace_dir)
        .map_err(miette::Report::new)?;
    let merged_text = document.as_ref().map(|doc| doc.text.as_str());
    let includes = document
        .as_ref()
        .and_then(|doc| doc.includes.clone())
        .unwrap_or_else(|| WorkspaceIncludes::clone(&loaded));
    if let Some(name) = includes.unavailable_packages().next() {
        let package_dir = pnpm_workspace::config_dependency_dir(&workspace_dir, name);
        let package_dir = package_dir.display();
        return Err(miette::miette!(
            code = "ERR_PNPM_CONFIG_DEPENDENCY_SETTINGS_UNAVAILABLE",
            r#"The settings of the config dependency "{name}" cannot be loaded because it is not installed in {package_dir}"#,
        ));
    }
    if includes.package_entries != loaded.package_entries {
        apply_entries(config, (&loaded, &includes), &workspace_dir)?;
        if let Some(text) = merged_text {
            apply_merged_patched_dependencies(config, text, &workspace_dir)?;
        }
    }
    config.workspace_includes = Some(Arc::new(includes));
    Ok(())
}

fn apply_merged_patched_dependencies(
    config: &mut Config,
    merged_text: &str,
    workspace_dir: &Path,
) -> Result<()> {
    let overridden = environment_settings()?;
    if overridden.contains_key("patchedDependencies")
        || config.cli_settings.contains("patchedDependencies")
    {
        return Ok(());
    }
    let merged = WorkspaceSettings::read_config_dependency_entry::<Host>(
        merged_text,
        &workspace_dir.join(pnpm_workspace::WORKSPACE_MANIFEST_FILENAME),
    )
    .map_err(miette::Report::new)?;
    config.patched_dependencies = None;
    config.unused_patch_policies.clear();
    config.patch_fixes.clear();
    let mut dummy = Config::default();
    merged.apply_to(&mut dummy, workspace_dir);
    config.patched_dependencies = dummy.patched_dependencies;
    config.unused_patch_policies = dummy.unused_patch_policies;
    config.patch_fixes = dummy.patch_fixes;
    if !overridden.contains_key("allowUnusedPatches")
        && !config.cli_settings.contains("allowUnusedPatches")
        && !overridden.contains_key("patchedDependencies.unused")
        && !config.cli_settings.contains("patchedDependencies.unused")
    {
        config.unused_patch_policy = dummy.unused_patch_policy;
        config.allow_unused_patches = dummy.allow_unused_patches;
    }
    Ok(())
}

/// Apply what changed between the `loaded` and the `installed` config
/// entries. A setting the installed entries no longer set returns to its
/// default, as one an `updateConfig` hook deletes does.
fn apply_entries(
    config: &mut Config,
    (loaded, installed): (&WorkspaceIncludes, &WorkspaceIncludes),
    base_dir: &Path,
) -> Result<()> {
    let input = TrustedSettings::from_resolved(config)
        .to_json()
        .into_diagnostic()
        .wrap_err("serialize the resolved settings")?;
    let mut current = input.clone();
    let environment = environment_settings()?;
    let installed_values = entry_settings(installed)?;
    for (key, _) in entry_settings(loaded)? {
        if !installed_values.contains_key(&key) {
            set_below_environment(&mut current, &environment, key, Value::Null);
        }
    }
    for (key, value) in installed_values {
        set_below_environment(&mut current, &environment, key, value);
    }
    apply_hook_delta(config, &input, &current, base_dir)
}

/// The settings the loaded config entries of `includes` set.
fn entry_settings(includes: &WorkspaceIncludes) -> Result<serde_json::Map<String, Value>> {
    let mut settings = serde_json::Map::new();
    for entry in includes.package_entries.values() {
        let PackageEntry::Loaded { path, text } = entry else {
            continue;
        };
        let entry = WorkspaceSettings::read_config_dependency_package_entry::<Host>(text, path)
            .map_err(miette::Report::new)?;
        if let Value::Object(values) = serde_json::to_value(entry).into_diagnostic()? {
            settings.extend(
                values
                    .into_iter()
                    .filter(|(_, value)| !value.is_null()),
            );
        }
    }
    Ok(settings)
}

/// The settings `PNPM_CONFIG_*` variables give, which a project setting does
/// not override.
fn environment_settings() -> Result<serde_json::Map<String, Value>> {
    let Value::Object(values) =
        TrustedSettings::from_pnpm_config_env::<Host>().to_json().into_diagnostic()?
    else {
        return Ok(serde_json::Map::new());
    };
    Ok(values
        .into_iter()
        .filter(|(_, value)| !value.is_null())
        .collect())
}

/// Set `key` to `value` unless the environment sets it. In a
/// [`SECTIONS_SET_BY_MEMBER`] section only the members the environment sets,
/// such as `audit.level` from `PNPM_CONFIG_AUDIT_LEVEL`, keep their value in
/// `current`, which has the command line on top of the environment. Any other
/// setting the environment gives, such as an `allowBuilds` map, keeps the
/// environment's value whole.
fn set_below_environment(
    current: &mut Value,
    environment: &serde_json::Map<String, Value>,
    key: String,
    value: Value,
) {
    let Some(environment_value) = environment.get(&key) else {
        current[key] = value;
        return;
    };
    let Value::Object(environment_members) = environment_value else {
        return;
    };
    if !SECTIONS_SET_BY_MEMBER.contains(&key.as_str()) {
        return;
    }
    let mut section = match value {
        Value::Object(members) => members,
        _ => serde_json::Map::new(),
    };
    for (member, member_value) in environment_members {
        let resolved = &current[&key][member];
        if !member_value.is_null() && !resolved.is_null() {
            section.insert(member.clone(), resolved.clone());
        }
    }
    current[key] = Value::Object(section);
}

#[cfg(test)]
mod tests;
