use crate::{
    UpdateWorkspaceManifestError,
    edit,
    manifest_lock::lock_workspace_manifest,
    model::Manifest,
    read_if_present,
    remove_manifest,
    routing::{
        ManifestTarget,
        WorkspaceManifests,
    },
    write_atomic,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::naming_cases::to_kebab_case;
use pnpm_workspace::{
    FETCH_FIELD_ALIASES,
    LOCKFILE_FIELD_ALIASES,
    SCRIPTS_FIELD_ALIASES,
    VIRTUAL_STORE_FIELD_ALIASES,
    is_cleared_by_null,
};
use std::{
    fs,
    path::Path,
};

/// Set or delete an arbitrary top-level field in the YAML manifest at `path`
/// (a `pnpm-workspace.yaml` or a global `config.yaml`), preserving the rest of
/// the document's formatting and writing back only when something changed.
///
/// A `null` `value` deletes the key; any other value sets it. When the
/// edit empties the document, the file is removed. Used by `pnpm config set` /
/// `pnpm config delete` for the keys routed to a YAML config file.
pub fn update_manifest_field(
    path: &Path,
    key: &str,
    value: &serde_json::Value,
) -> Result<(), UpdateWorkspaceManifestError> {
    let target = ManifestTarget::root_manifest(path);
    update_target_field(&target, key, value, WritePrivacy::InheritOrUmask)
}

/// [`update_manifest_field`] with owner-only (`0600`) permissions, tightening
/// even an existing readable file. Used when `pnpm config set --global` writes
/// sections that may carry signing keys.
pub fn update_private_manifest_field(
    path: &Path,
    key: &str,
    value: &serde_json::Value,
) -> Result<(), UpdateWorkspaceManifestError> {
    let target = ManifestTarget::root_manifest(path);
    update_target_field(&target, key, value, WritePrivacy::OwnerOnly)
}

/// [`update_manifest_field`] for a workspace setting of `dir`, written to the
/// file of the workspace that owns `key`: the root `pnpm-workspace.yaml`, or a
/// file it includes. A file an edit empties is removed only when it is the
/// root manifest.
pub fn update_workspace_setting(
    dir: &Path,
    key: &str,
    value: &serde_json::Value,
) -> Result<(), UpdateWorkspaceManifestError> {
    let _lock = lock_workspace_manifest(dir)?;
    let manifests = WorkspaceManifests::read(dir)?;
    let target = manifests.target_for_setting(key)?;
    let value = target.setting_from(dir, key, value);
    manifests.check_setting_write(&target, key, &value)?;
    update_target_field(&target, key, &value, WritePrivacy::InheritOrUmask)
}

/// Whether a config dependency of `dir`'s workspace owns the setting `key`,
/// which no write may then change.
pub fn is_owned_by_config_dependency(
    dir: &Path,
    key: &str,
) -> Result<bool, UpdateWorkspaceManifestError> {
    match WorkspaceManifests::read(dir)?.target_for_setting(key) {
        Ok(_) => Ok(false),
        Err(UpdateWorkspaceManifestError::OwnedByConfigDependency { .. }) => Ok(true),
        Err(error) => Err(error),
    }
}

#[derive(Clone, Copy)]
pub(super) enum WritePrivacy {
    InheritOrUmask,
    OwnerOnly,
}

fn update_target_field(
    target: &ManifestTarget,
    key: &str,
    value: &serde_json::Value,
    privacy: WritePrivacy,
) -> Result<(), UpdateWorkspaceManifestError> {
    let path = target.path.as_path();
    let original = read_if_present(path)?;
    if let Some(text) = &original {
        reject_shadowed_setting(path, text, key, value)?;
    }
    let edit = edit_manifest_field(original.as_deref(), key, value)
        .map_err(|error| map_edit_field_error(path, error))?;

    let text = match edit {
        ManifestEdit::Unchanged => {
            if let (WritePrivacy::OwnerOnly, Some(existing)) = (privacy, original.as_deref()) {
                pnpm_fs::write_atomic_private(path, existing.as_bytes())
                    .map_err(|source| UpdateWorkspaceManifestError::Write {
                        path: path.to_path_buf(),
                        source,
                    })?;
            }
            return Ok(());
        }
        ManifestEdit::Remove if !target.included => return remove_manifest(path),
        ManifestEdit::Remove => String::new(),
        ManifestEdit::Write(text) => text,
    };

    write_target_text(path, !value.is_null(), &text, privacy)
}

fn reject_shadowed_setting(
    path: &Path,
    text: &str,
    key: &str,
    new_value: &serde_json::Value,
) -> Result<(), UpdateWorkspaceManifestError> {
    let Some((section, path_in_section)) = grouped_field(key) else { return Ok(()) };
    let document = pnpm_yaml_document_sync::parse(text)
        .map_err(|source| UpdateWorkspaceManifestError::Edit { path: path.to_owned(), source })?;
    // A delete also clears the kebab-case spelling, in a later update.
    let has_flat_setting = document.get(key).is_some()
        || document
            .get(to_kebab_case(key))
            .is_some();
    if new_value.is_null() && has_flat_setting {
        return Ok(());
    }
    let Some(nested) = shadowed_nested_setting(&document, key, section, path_in_section) else {
        return Ok(());
    };
    Err(UpdateWorkspaceManifestError::ShadowedSetting {
        path: path.to_owned(),
        key: key.to_owned(),
        nested,
    })
}

/// A scalar `perBranch` is the `enabled` shorthand when it is a boolean or
/// an environment placeholder that can expand to one.
pub(super) fn is_scalar_per_branch(value: &serde_json::Value) -> bool {
    value.is_boolean()
        || value
            .as_str()
            .is_some_and(|text| !pnpm_env_placeholders::placeholder_ranges(text).is_empty())
}

/// A scalar `fetch.retries` holds `max`, a scalar `lockfile.perBranch` holds
/// `enabled`, and a scalar `virtualStore` holds `type`.
fn is_scalar_shorthand_of(value: &serde_json::Value, field: &str) -> bool {
    match field {
        "max" => value.is_number(),
        "enabled" => is_scalar_per_branch(value),
        "type" => value.is_string(),
        _ => false,
    }
}

/// The nested setting that shadows the flat `key`, when it holds a value or a
/// `null` that clears one.
fn shadowed_nested_setting(
    document: &serde_json::Value,
    key: &str,
    section: &str,
    path_in_section: &[&str],
) -> Option<String> {
    let mut value = document.get(section)?;
    let mut nested = section.to_owned();
    for field in path_in_section {
        if is_scalar_shorthand_of(value, field) {
            break;
        }
        value = value.get(*field)?;
        nested = format!("{nested}.{field}");
    }
    (!value.is_null() || is_cleared_by_null(key)).then_some(nested)
}

/// The section, and the path in it, that take precedence over the flat
/// setting `key`.
fn grouped_field(key: &str) -> Option<(&'static str, &'static [&'static str])> {
    match key {
        "trustPolicyExclude" => Some(("trustPolicy", &["exclude"])),
        "trustPolicyExcludePrune" => Some(("trustPolicy", &["unused"])),
        "trustPolicyIgnoreAfter" => Some(("trustPolicy", &["ignoreAfter"])),
        "enableGlobalVirtualStore" => Some(("virtualStore", &["type"])),
        _ => [
            ("lockfile", LOCKFILE_FIELD_ALIASES.as_slice()),
            ("fetch", FETCH_FIELD_ALIASES.as_slice()),
            ("virtualStore", VIRTUAL_STORE_FIELD_ALIASES.as_slice()),
            ("scripts", SCRIPTS_FIELD_ALIASES.as_slice()),
        ]
        .into_iter()
        .find_map(|(section, aliases)| {
            aliases
                .iter()
                .find(|(_, alias)| *alias == key)
                .map(|(path, _)| (section, *path))
        }),
    }
}

fn map_edit_field_error(
    path: &Path,
    error: EditManifestFieldError,
) -> UpdateWorkspaceManifestError {
    match error {
        EditManifestFieldError::Edit(source) => {
            UpdateWorkspaceManifestError::Edit { path: path.to_path_buf(), source }
        }
        EditManifestFieldError::Parse { source } => {
            UpdateWorkspaceManifestError::Parse { path: path.to_path_buf(), source }
        }
        EditManifestFieldError::UnsupportedInlineBlock { key } => {
            UpdateWorkspaceManifestError::UnsupportedInlineBlock { path: path.to_path_buf(), key }
        }
    }
}

pub(super) fn write_target_text(
    path: &Path,
    ensure_parent_dir: bool,
    text: &str,
    privacy: WritePrivacy,
) -> Result<(), UpdateWorkspaceManifestError> {
    // A `set` may target a config directory that does not exist yet
    // (`pnpm config set --global`). Create the directory recursively before
    // the write; a `delete` never needs it (the file, hence its parent,
    // already exists).
    if ensure_parent_dir
        && let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .map_err(|source| UpdateWorkspaceManifestError::Write {
                path: path.to_path_buf(),
                source,
            })?;
    }

    let write_result = match privacy {
        WritePrivacy::InheritOrUmask => write_atomic(path, text),
        WritePrivacy::OwnerOnly => pnpm_fs::write_atomic_private(path, text.as_bytes()),
    };
    write_result.map_err(|source| UpdateWorkspaceManifestError::Write {
        path: path.to_path_buf(),
        source,
    })
}

/// What [`edit_manifest_field`] leaves the caller to do with the file the
/// `original` text came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestEdit {
    /// The document already says what the edit wanted it to say.
    Unchanged,
    /// Replace the file's contents with this text.
    Write(String),
    /// The edit left no keys behind, so the file should go with them.
    Remove,
}

/// Failure to apply [`edit_manifest_field`], for the caller to pair with the
/// path it read.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum EditManifestFieldError {
    #[display("Failed to edit the document as YAML: {_0}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_EDIT))]
    Edit(#[error(source)] Box<yamlpatch::Error>),

    #[display("Failed to parse the document as YAML: {source}")]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_PARSE))]
    Parse {
        #[error(source)]
        source: Box<serde_saphyr::Error>,
    },

    #[display(
        "Cannot edit {key:?}: the document uses an inline YAML value that cannot be edited in place (a multi-line flow collection, an alias, or a scalar). Reformat it to block style and try again."
    )]
    #[diagnostic(code(ERR_PNPM_WORKSPACE_MANIFEST_WRITER_UNSUPPORTED_INLINE_BLOCK))]
    UnsupportedInlineBlock { key: String },
}

/// Set or delete a top-level field of the YAML document `original`, returning
/// the text to write back rather than touching the filesystem, so a caller that
/// owns its own I/O (`pnpm login` writing through its capability seam) can
/// reuse the format-preserving edit. [`update_manifest_field`] is this function
/// plus the read and the atomic write.
///
/// A `null` `value` deletes the key; any other value sets it. `None` `original`
/// is a document that does not exist yet.
pub fn edit_manifest_field(
    original: Option<&str>,
    key: &str,
    value: &serde_json::Value,
) -> Result<ManifestEdit, EditManifestFieldError> {
    let mut manifest =
        Manifest::parse(original).map_err(|source| EditManifestFieldError::Parse { source })?;

    if edit::document_root_is_inline(manifest.document.text()) {
        return Err(EditManifestFieldError::UnsupportedInlineBlock { key: key.to_string() });
    }

    let changed = edit_setting(&mut manifest, key, value)?;
    if !changed {
        return Ok(ManifestEdit::Unchanged);
    }
    if manifest.document.keys.is_empty() {
        return Ok(ManifestEdit::Remove);
    }
    Ok(ManifestEdit::Write(manifest.document.into_text().map_err(EditManifestFieldError::Edit)?))
}

fn edit_setting(
    manifest: &mut Manifest,
    key: &str,
    value: &serde_json::Value,
) -> Result<bool, EditManifestFieldError> {
    let option = match key {
        "catalogMode" => Some("mode"),
        "saveCatalogName" => Some("defaultSaveTarget"),
        _ => None,
    };
    if let Some(option) = option
        && manifest.document.sections.catalog() == ["catalog", "entries"]
    {
        if edit::has_unsupported_inline_value(manifest.document.text(), &["catalog"]) {
            return Err(EditManifestFieldError::UnsupportedInlineBlock { key: "catalog".into() });
        }
        let mut changed = edit::edit_catalog_option(manifest, option, value);
        changed |= edit::remove_top_level_field(manifest, key);
        return Ok(changed);
    }
    Ok(if value.is_null() {
        edit::remove_top_level_field(manifest, key)
    } else {
        edit::set_top_level_field(manifest, key, value)
    })
}
