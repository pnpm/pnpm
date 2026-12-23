use super::{
    ConfigError,
    ConfigFlags,
    get_config_file_info,
    resolve_global,
    validate_yaml_target_key,
};
use pnpm_config::{
    Config,
    YamlConfigTarget,
    config_types,
    naming_cases,
    property_path::Segment,
};
use pnpm_workspace_manifest_writer::{
    SettingInput,
    update_nested_setting,
};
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
    let key = target_key(root, scope, &input)?;
    let (dir, _) = get_config_file_info(&key, global, config, dir)?;
    let normalized;
    if key == "globalPackagesConfig" && pnpm_config::known_settings::is_known_setting_key(fields[0])
    {
        normalized = naming_cases::to_camel_case(fields[0]);
        fields[0] = &normalized;
    }
    update_nested_setting(&dir, scope, &key, fields, input)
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
