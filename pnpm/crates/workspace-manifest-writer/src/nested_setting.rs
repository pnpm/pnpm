use super::{
    field_updates::{
        WritePrivacy,
        is_scalar_per_branch,
        write_target_text,
    },
    manifest_lock::lock_workspace_manifest,
    read_if_present,
    routing::{
        ManifestTarget,
        WorkspaceManifests,
    },
};
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_config::{
    GLOBAL_CONFIG_YAML_FILENAME,
    YamlConfigTarget,
    protected_settings::carries_global_credentials,
    validate_nested_setting,
};
use pnpm_workspace::{
    SettingSlot,
    WorkspaceIncludes,
};
use serde_json::{
    Map,
    Value,
};
use std::path::Path;

pub enum SettingInput {
    Plain(String),
    Json(Value),
}

impl From<SettingInput> for Value {
    fn from(input: SettingInput) -> Self {
        match input {
            SettingInput::Plain(text) => Self::String(text),
            SettingInput::Json(value) => value,
        }
    }
}

impl SettingInput {
    fn candidates(self, key: &str, fields: &[&str]) -> (Value, Option<Value>) {
        let text = match self {
            Self::Plain(text) => text,
            Self::Json(value) => return (value, None),
        };
        let raw = text.trim();
        if let Ok(boolean) = raw.parse::<bool>() {
            if is_boolean_field(key, fields) {
                return (Value::Bool(boolean), None);
            }
            return (Value::String(text), Some(Value::Bool(boolean)));
        }
        let number = raw
            .parse::<serde_json::Number>()
            .ok()
            .map(Value::Number);
        (Value::String(text), number)
    }
}

/// Whether the field holds a boolean, though its section also parses with the
/// text `"true"` in its place.
fn is_boolean_field(root: &str, fields: &[&str]) -> bool {
    let (key, path) = match (root, fields) {
        ("globalPackagesConfig", [setting, rest @ ..]) => (*setting, rest),
        path => path,
    };
    matches!(
        (key, path),
        ("allowBuilds", [_])
            | ("permissions", [_, "build"] | ["rules", _, "build"])
            | ("workspace", ["localResolution", "transitive"]),
    )
}

/// Set a field in the raw YAML mapping owned by this scope, preserving sibling entries.
pub fn update_nested_setting(
    dir: &Path,
    scope: YamlConfigTarget,
    key: &str,
    fields: &[&str],
    input: SettingInput,
) -> miette::Result<()> {
    let _lock =
        (scope == YamlConfigTarget::Project).then(|| lock_workspace_manifest(dir)).transpose()?;
    let (target, includes) = setting_target(dir, scope, key, fields)?;
    let text = read_if_present(&target.path)?.unwrap_or_default();
    let original = pnpm_yaml_document_sync::parse(&text)
        .into_diagnostic()
        .wrap_err_with(|| format!("reading {}", target.path.display()))?;
    let mut document = initial_document(&original);
    let (value, fallback) = input.candidates(key, fields);
    let value =
        if target.included { rebase_field(&target, dir, key, fields, value)? } else { value };
    if !set_field(&mut document, key, fields, value)? {
        return Ok(());
    }
    validate_section(&mut document, key, fields, scope, fallback)?;
    let section = &document[key];
    if let Some(includes) = includes {
        includes.check_setting_write(
            &target.path,
            key,
            &yaml_serde::to_value(section).into_diagnostic()?,
        )?;
    }
    let privacy = write_privacy(scope, key, section);
    let updated = pnpm_yaml_document_sync::sync_parsed(&text, &original, &document)
        .into_diagnostic()
        .wrap_err_with(|| format!("editing {}", target.path.display()))?;
    if updated != text || matches!(privacy, WritePrivacy::OwnerOnly) {
        write_target_text(&target.path, true, &updated, privacy)?;
    }
    Ok(())
}

fn initial_document(original: &Value) -> Value {
    if original.is_null() { Value::Object(Map::new()) } else { original.clone() }
}

fn write_privacy(scope: YamlConfigTarget, key: &str, section: &Value) -> WritePrivacy {
    if scope == YamlConfigTarget::Global && carries_global_credentials(key, section) {
        WritePrivacy::OwnerOnly
    } else {
        WritePrivacy::InheritOrUmask
    }
}

fn validate_section(
    document: &mut Value,
    key: &str,
    fields: &[&str],
    scope: YamlConfigTarget,
    fallback: Option<Value>,
) -> miette::Result<()> {
    if matches!(key, "catalog" | "catalogs")
        && document.get("catalog").is_some()
        && document.pointer("/catalogs/default").is_some()
    {
        miette::bail!(
            "The default catalog already exists. Set the field under its existing YAML key.",
        );
    }
    if let Err(reason) = validate_nested_setting(key, &document[key], scope) {
        let error = miette::miette!("Invalid value for {key:?}: {reason}");
        let Some(scalar) = fallback else {
            return Err(error);
        };
        let field = fields
            .iter()
            .try_fold(&mut document[key], |node, name| node.get_mut(*name))
            .expect("set_field inserted this field");
        *field = scalar;
        validate_nested_setting(key, &document[key], scope).map_err(|_| error)?;
    }
    Ok(())
}

fn setting_target(
    dir: &Path,
    scope: YamlConfigTarget,
    key: &str,
    fields: &[&str],
) -> miette::Result<(ManifestTarget, Option<WorkspaceIncludes>)> {
    let Some((first, _)) = fields.split_first() else {
        miette::bail!("Expected a field of {key:?}");
    };
    Ok(match scope {
        YamlConfigTarget::Global => {
            (ManifestTarget::root_manifest(&dir.join(GLOBAL_CONFIG_YAML_FILENAME)), None)
        }
        YamlConfigTarget::Project => {
            let manifests = WorkspaceManifests::read(dir)?;
            let target = if key == "catalogs" {
                manifests.target_for(&SettingSlot::Catalog((*first).to_owned()))?
            } else {
                manifests.target_for_setting(key)?
            };
            (target, manifests.includes)
        }
    })
}

fn rebase_field(
    target: &ManifestTarget,
    dir: &Path,
    key: &str,
    fields: &[&str],
    value: Value,
) -> miette::Result<Value> {
    let wrapped = fields
        .iter()
        .rev()
        .fold(value, |inner, name| Value::Object(Map::from_iter([((*name).to_owned(), inner)])));
    let mut rebased = target.setting_from(dir, key, &wrapped);
    fields
        .iter()
        .try_fold(&mut rebased, |node, name| node.get_mut(*name))
        .map(Value::take)
        .ok_or_else(|| miette::miette!("Cannot rebase a field of {key:?}"))
}

fn normalize_scalar_section(document: &mut Value, key: &str, fields: &[&str], value: &Value) {
    if key == "trustPolicy"
        && !value.is_null()
        && let Some(mode @ Value::String(_)) = document.get_mut(key)
    {
        *mode = serde_json::json!({ "mode": mode });
        return;
    }
    if key == "fetch"
        && let ["retries", retry_field] = fields
        && (!value.is_null() || *retry_field == "max")
        && let Some(max @ Value::Number(_)) = document.pointer_mut("/fetch/retries")
    {
        *max = serde_json::json!({ "max": max });
        return;
    }
    if expand_scalar_shorthand(document, key, fields, value) {
        return;
    }
    if !value.is_null() {
        expand_enabled_lockfile(document, key, fields);
    }
    match (key, fields) {
        ("lockfile", ["perBranch", branch_field]) => normalize_scalar_per_branch(
            document.pointer_mut("/lockfile/perBranch"),
            value,
            branch_field,
        ),
        ("globalPackagesConfig", ["lockfile", "perBranch", branch_field]) => {
            normalize_scalar_per_branch(
                document.pointer_mut("/globalPackagesConfig/lockfile/perBranch"),
                value,
                branch_field,
            );
        }
        _ => {}
    }
}

/// A scalar `virtualStore` is the section with only `type` set, and a scalar
/// `workspace.localResolution` is the object with only `mode` set.
fn expand_scalar_shorthand(
    document: &mut Value,
    key: &str,
    fields: &[&str],
    value: &Value,
) -> bool {
    let (pointer, field, scalar_field) = match (key, fields) {
        ("virtualStore", [field]) => ("/virtualStore", field, "type"),
        ("globalPackagesConfig", ["virtualStore", field]) => {
            ("/globalPackagesConfig/virtualStore", field, "type")
        }
        ("workspace", ["localResolution", field]) => ("/workspace/localResolution", field, "mode"),
        _ => return false,
    };
    if value.is_null() && *field != scalar_field {
        return false;
    }
    let Some(scalar @ Value::String(_)) = document.pointer_mut(pointer) else {
        return false;
    };
    *scalar = serde_json::json!({ scalar_field: scalar });
    true
}

/// `lockfile: true` is the enabled section with no field set.
fn expand_enabled_lockfile(document: &mut Value, key: &str, fields: &[&str]) {
    let pointer = match (key, fields) {
        ("lockfile", _) => "/lockfile",
        ("globalPackagesConfig", ["lockfile", _, ..]) => "/globalPackagesConfig/lockfile",
        _ => return,
    };
    if let Some(enabled @ Value::Bool(true)) = document.pointer_mut(pointer) {
        *enabled = Value::Object(Map::new());
    }
}

fn normalize_scalar_per_branch(enabled: Option<&mut Value>, value: &Value, branch_field: &str) {
    let Some(enabled) = enabled else { return };
    if (value.is_null() && branch_field != "enabled") || !is_scalar_per_branch(enabled) {
        return;
    }
    let shorthand = enabled.take();
    *enabled = serde_json::json!({ "enabled": shorthand });
}

fn set_field(
    document: &mut Value,
    key: &str,
    fields: &[&str],
    value: Value,
) -> miette::Result<bool> {
    let (field, parents) = fields.split_last().expect("the caller checked for a field");
    normalize_scalar_section(document, key, fields, &value);
    let mut parent = document;
    for name in std::iter::once(key).chain(parents.iter().copied()) {
        if value.is_null() && !parent.get(name).is_some_and(Value::is_object) {
            return Ok(false);
        }
        let mapping = as_mapping(parent, name)?;
        parent = mapping
            .entry(name)
            .or_insert_with(|| Value::Object(Map::new()));
    }
    let mapping = as_mapping(parent, field)?;
    if value.is_null() {
        return Ok(mapping.remove(*field).is_some());
    }
    mapping.insert((*field).to_owned(), value);
    Ok(true)
}

fn as_mapping<'a>(node: &'a mut Value, field: &str) -> miette::Result<&'a mut Map<String, Value>> {
    node.as_object_mut()
        .ok_or_else(|| miette::miette!("Cannot set {field:?}: its parent must be a mapping"))
}
