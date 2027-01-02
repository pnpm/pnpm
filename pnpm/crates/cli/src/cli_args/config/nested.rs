use super::{
    ConfigError,
    ConfigFlags,
    get_config_file_info,
    resolve_global,
    validate_yaml_target_key,
    values::global_package_setting_name,
};
use pnpm_config::{
    Config,
    YamlConfigTarget,
    config_types,
    naming_cases,
    property_path::Segment,
};
use pnpm_workspace::SCRIPTS_FIELD_ALIASES;
use pnpm_workspace_manifest_writer::{
    SettingInput,
    update_nested_setting,
};
use serde_json::Value;
use std::path::Path;

pub(super) fn set(
    config: &Config,
    dir: &Path,
    flags: ConfigFlags,
    segments: &[Segment],
    input: SettingInput,
) -> miette::Result<()> {
    if let Some(key) = pnpm_config::property_path::unsafe_key(segments) {
        miette::bail!("Key {key:?} is not allowed in a property path");
    }
    let mut keys: Vec<_> = segments
        .iter()
        .map(|segment| match segment {
            Segment::Key(key) => Ok(key.as_str()),
            Segment::Index(_) => Err(ConfigError::SetDeepKey),
        })
        .collect::<Result<_, _>>()?;
    let (root, fields) = keys.split_first_mut().expect("a nested path has a root");
    let global = resolve_global(flags);
    let scope = if global { YamlConfigTarget::Global } else { YamlConfigTarget::Project };
    if config_types::is_ini_config_key(root)
        || config_types::is_ini_config_key(&naming_cases::to_kebab_case(root))
    {
        return Err(ConfigError::SetDeepKey.into());
    }
    let key = nested_target_key(root, fields, global, scope, &input)?;
    let (dir, _) = get_config_file_info(&key, global, config, dir)?;
    let normalized = global_package_setting_name(&key, fields[0]);
    if let Some(name) = &normalized {
        fields[0] = name;
    }
    update_nested_setting(&dir, scope, &key, fields, input)
}

/// Check a whole custom YAML section written with `config set`. In the global
/// config, only `lockfile.excludeLinks` is allowed through under `lockfile`.
pub(super) fn yaml_target_key(
    key: &str,
    target: YamlConfigTarget,
    value: &Value,
) -> Result<String, ConfigError> {
    if target == YamlConfigTarget::Global
        && naming_cases::to_camel_case(key) == "lockfile"
        && is_global_lockfile_section(value)
    {
        return Ok("lockfile".to_string());
    }
    let key = validate_yaml_target_key(key, target)?;
    if let Value::Object(section) = value {
        for field in section.keys() {
            reject_project_only_scripts_field(&key, field, target)?;
        }
    }
    Ok(key)
}

fn nested_target_key(
    root: &str,
    fields: &[&str],
    global: bool,
    scope: YamlConfigTarget,
    input: &SettingInput,
) -> Result<String, ConfigError> {
    if global && root == "lockfile" && fields.len() == 1 && fields[0] == "excludeLinks" {
        return Ok(root.to_string());
    }
    let key = target_key(root, scope, input)?;
    if !matches!(input, SettingInput::Json(value) if value.is_null()) {
        reject_project_only_scripts_field(&key, fields[0], scope)?;
    }
    Ok(key)
}

/// Refuse a field of the global `scripts` section whose flat setting the
/// global config file cannot hold.
fn reject_project_only_scripts_field(
    key: &str,
    field: &str,
    target: YamlConfigTarget,
) -> Result<(), ConfigError> {
    if key != "scripts" || target != YamlConfigTarget::Global {
        return Ok(());
    }
    let Some((_, flat_setting)) = SCRIPTS_FIELD_ALIASES
        .iter()
        .find(|(path, _)| *path == [field])
    else {
        return Ok(());
    };
    if config_types::is_config_file_key(&naming_cases::to_kebab_case(flat_setting)) {
        return Ok(());
    }
    Err(ConfigError::SetUnsupportedYamlConfigKey {
        key: format!("{key}.{field}"),
        hint: "Try setting them instead to the local pnpm-workspace.yaml file".to_string(),
    })
}

fn is_global_lockfile_section(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|section| {
            !section.is_empty()
                && section
                    .iter()
                    .all(|(field, value)| field == "excludeLinks" && !value.is_null())
        })
}

/// The root key of a nested setting. A delete (JSON `null`) is normalized
/// without the set-only checks so it can reach a hand-edited key pnpm
/// refuses to set.
fn target_key(
    root: &str,
    scope: YamlConfigTarget,
    input: &SettingInput,
) -> Result<String, ConfigError> {
    if matches!(input, SettingInput::Json(value) if value.is_null()) {
        return Ok(naming_cases::to_camel_case(root));
    }
    validate_yaml_target_key(root, scope)
}
