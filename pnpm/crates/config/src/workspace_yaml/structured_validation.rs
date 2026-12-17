//! Shape validation for structured YAML settings written by `pnpm config set`.
//!
//! Scalar settings are coerced by `castField`; structured sections validate
//! through the YAML reader's placeholder-aware parser so `pnpm config set`
//! accepts `${VAR}` / `${VAR:-fallback}` placeholders while refusing values
//! that later commands would reject on load.

use super::{
    MachineSettings,
    Path,
    SystemEnv,
    WORKSPACE_MANIFEST_FILENAME,
    WorkspaceSettings,
    has_env_placeholder,
    parse_settings,
    validation::is_valid_concurrency_group_name,
};
use serde::de::DeserializeOwned;
use serde_json::{
    Map,
    Value,
};

/// Which YAML configuration file `pnpm config set` is targeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YamlConfigTarget {
    /// Global `<configDir>/config.yaml` (machine-controlled).
    Global,
    /// Project `pnpm-workspace.yaml` (repository-controlled).
    Project,
}

/// Validate `value` for a structured config-file key (`camelCase`). Non-structured
/// keys and `null` (deletion) return `Ok(())`.
pub fn validate_structured_setting(
    camel_key: &str,
    value: &Value,
    target: YamlConfigTarget,
) -> Result<(), String> {
    if value.is_null() {
        return Ok(());
    }
    match camel_key {
        "macosBackup" => {
            reject_unknown_fields(value, &["excludeModulesDir", "excludeStoreDir"])?;
            parse_yaml_setting::<MachineSettings>(camel_key, value).map(|_| ())
        }
        "tools" => {
            require_object(value)?;
            parse_yaml_setting::<MachineSettings>(camel_key, value).map(|_| ())
        }
        "skills" => validate_skills(value, target),
        "nodePackageMap" => {
            reject_unknown_fields(value, &["mode", "type"])?;
            parse_workspace_yaml_setting(camel_key, value, target).map(|_| ())
        }
        "sideEffectsCache" => {
            if value.is_object() {
                reject_unknown_fields(value, &["read", "write", "remote", "exclude", "key"])?;
            }
            parse_workspace_yaml_setting(camel_key, value, target).map(|_| ())
        }
        "concurrencyGroups" => validate_concurrency_groups(value, target),
        "editor" => parse_workspace_yaml_setting(camel_key, value, target).map(|_| ()),
        "globalPackagesConfig" => validate_global_packages(value),
        "permissions"
        | "overrides"
        | "ghReleaseTools"
        | "catalog"
        | "remoteSideEffectsCache"
        | "remoteCache"
        | "namedRegistries"
        | "nodeDownloadMirrors"
        | "registries" => {
            require_object(value)?;
            parse_workspace_yaml_setting(camel_key, value, target).map(|_| ())
        }
        _ => Ok(()),
    }
}

/// Check the complete section after a nested write, including settings whose
/// declared type precludes addressing them as a mapping.
pub fn validate_nested_setting(
    key: &str,
    section: &Value,
    target: YamlConfigTarget,
) -> Result<(), String> {
    validate_structured_setting(key, section, target)?;
    if target == YamlConfigTarget::Global {
        parse_yaml_setting::<MachineSettings>(key, section)?;
    }
    parse_workspace_yaml_setting(key, section, target).map(|_| ())
}

/// Turn a plain string into a one-item list when the key holds a list: the
/// loader reads the list and refuses the bare string. `true` and `false` count
/// as plain strings here, since `config set` reads them as booleans. Any other
/// value comes back unchanged.
#[must_use]
pub fn wrap_scalar_for_list_setting(
    camel_key: &str,
    value: Value,
    target: YamlConfigTarget,
) -> Value {
    let text = match &value {
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        _ => return value,
    };
    if validate_nested_setting(camel_key, &value, target).is_ok() {
        return value;
    }
    let list = Value::Array(vec![Value::String(text)]);
    if validate_nested_setting(camel_key, &list, target).is_ok() { list } else { value }
}

fn validate_concurrency_groups(value: &Value, target: YamlConfigTarget) -> Result<(), String> {
    require_object(value)?;
    let settings = parse_workspace_yaml_setting("concurrencyGroups", value, target)?;
    if let Some(group) = settings.concurrency_groups
        .iter()
        .flat_map(|groups| groups.keys())
        .filter(|group| !has_env_placeholder(group))
        .find(|group| !is_valid_concurrency_group_name(group))
    {
        return Err(format!("invalid concurrency group name {group:?}"));
    }
    Ok(())
}

fn validate_global_packages(value: &Value) -> Result<(), String> {
    require_object(value)?;
    let settings = parse_yaml_setting::<MachineSettings>("globalPackagesConfig", value)?;
    settings.global_packages_config
        .map(|section| section.validate_all_sections())
        .unwrap_or(Ok(()))
        .map_err(|error| error.to_string())
}

fn require_object(value: &Value) -> Result<&Map<String, Value>, String> {
    value.as_object().ok_or_else(|| "expected a JSON object".to_string())
}

/// A project may set only the empty `skills.dirs`, which turns agent skills
/// off: the loader ignores a list there.
fn validate_skills(value: &Value, target: YamlConfigTarget) -> Result<(), String> {
    reject_unknown_fields(value, &["dirs", "gitignore"])?;
    parse_workspace_yaml_setting("skills", value, target)?;
    let lists_dirs = value
        .get("dirs")
        .and_then(Value::as_array)
        .is_some_and(|dirs| !dirs.is_empty());
    if target == YamlConfigTarget::Project && lists_dirs {
        return Err(
            "a project may set only an empty list, which turns agent skills off. Set the directories in the global config.yaml"
                .to_string(),
        );
    }
    Ok(())
}

fn reject_unknown_fields(value: &Value, allowed_fields: &[&str]) -> Result<(), String> {
    let object = require_object(value)?;
    if let Some(unknown) = object
        .keys()
        .find(|field| !allowed_fields.contains(&field.as_str()))
    {
        return Err(format!("unknown field {unknown:?}"));
    }
    Ok(())
}

fn parse_workspace_yaml_setting(
    camel_key: &str,
    value: &Value,
    target: YamlConfigTarget,
) -> Result<WorkspaceSettings, String> {
    let settings = parse_yaml_setting::<WorkspaceSettings>(camel_key, value)?;
    settings.validate_all_sections().map_err(|error| error.to_string())?;
    match target {
        YamlConfigTarget::Project => {
            settings.refuse_unexpanded_registries().map_err(|error| error.to_string())?;
            settings
                .reject_repo_controlled_trust_material(Path::new(WORKSPACE_MANIFEST_FILENAME))
                .map_err(|error| error.to_string())?;
        }
        YamlConfigTarget::Global => {}
    }
    Ok(settings)
}

fn parse_yaml_setting<Settings: DeserializeOwned + Default>(
    camel_key: &str,
    value: &Value,
) -> Result<Settings, String> {
    let yaml = render_yaml_top_level_field(camel_key, value);
    parse_settings::<SystemEnv, Settings>(&yaml).map_err(|error| error.to_string())
}

/// Render a top-level YAML `key: value` block. Scalars render inline; objects
/// and arrays render as an indented block body via [`yaml_serde`].
#[must_use]
#[expect(clippy::missing_panics_doc, reason = "every JSON value serializes to both YAML and JSON")]
pub fn render_yaml_top_level_field(key: &str, value: &Value) -> String {
    let key_text = render_yaml_scalar(key);
    match value {
        Value::String(scalar) => format!("{key_text}: {}\n", render_yaml_scalar(scalar)),
        Value::Number(number) => format!("{key_text}: {number}\n"),
        Value::Bool(boolean) => format!("{key_text}: {boolean}\n"),
        Value::Null => format!("{key_text}: null\n"),
        Value::Array(_) | Value::Object(_) => {
            let body =
                yaml_serde::to_string(value).expect("serializing a JSON value to YAML never fails");
            // The YAML emitter treats these as line breaks and indents the
            // text after them, which readers then keep as value content. The
            // JSON flow collection stays on the key's line, the only flow
            // shape the workspace manifest writer can edit later.
            if body.contains(['\u{2028}', '\u{2029}']) {
                let json = serde_json::to_string(value)
                    .expect("serializing a JSON value to JSON never fails");
                return format!("{key_text}: {}\n", escape_yaml_line_separators(&json));
            }
            let mut out = format!("{key_text}:\n");
            for line in body.lines() {
                if line.is_empty() {
                    out.push('\n');
                } else {
                    out.push_str("  ");
                    out.push_str(line);
                    out.push('\n');
                }
            }
            out
        }
    }
}

fn render_yaml_scalar(value: &str) -> String {
    if value.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return escape_yaml_line_separators(
            &serde_json::to_string(value).expect("serializing a string scalar to JSON never fails"),
        );
    }
    let rendered = yaml_serde::to_string(&yaml_serde::Value::from(value))
        .expect("serializing a string scalar to YAML never fails");
    let single_line = rendered.strip_suffix('\n').unwrap_or(&rendered);
    if single_line.contains(['\n', '\r']) {
        escape_yaml_line_separators(
            &serde_json::to_string(value).expect("serializing a string scalar to JSON never fails"),
        )
    } else {
        single_line.to_string()
    }
}

/// YAML 1.1 readers treat these as line breaks even inside quoted scalars, so
/// a raw one can fold into the surrounding value. JSON's `\u` escapes mean
/// the same thing to a YAML reader and keep the character verbatim.
fn escape_yaml_line_separators(text: &str) -> String {
    text.replace('\u{85}', r"\u0085")
        .replace('\u{2028}', r"\u2028")
        .replace('\u{2029}', r"\u2029")
}
