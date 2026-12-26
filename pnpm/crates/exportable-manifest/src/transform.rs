//! Final normalization pass applied to a publish manifest. The four
//! steps run in order: required-field validation, `bin` normalization,
//! `peerDependenciesMeta` defaulting, then `repository` normalization.

use crate::normalize_repository;
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_package_manifest::is_truthy;
use serde_json::{
    Map,
    Value,
};

/// Failures raised while transforming a publish manifest.
#[derive(Debug, Display, Error, Diagnostic, PartialEq, Eq)]
#[non_exhaustive]
pub enum TransformError {
    /// A `name` / `version` field required by the registry is missing.
    #[display("Missing required field \"{field}\"")]
    #[diagnostic(code(ERR_PNPM_MISSING_REQUIRED_FIELD))]
    MissingRequiredField { field: &'static str },

    #[display("Invalid package name \"{name}\".")]
    #[diagnostic(code(ERR_PNPM_INVALID_PACKAGE_NAME))]
    InvalidPackageName { name: String },

    /// A string `bin` was declared on a package whose scoped name has
    /// no `/` segment to derive the command name from.
    #[display("The name \"{invalid_name}\" is not a valid scoped package name")]
    #[diagnostic(code(ERR_PNPM_INVALID_SCOPED_PACKAGE_NAME))]
    InvalidScopedPackageName { invalid_name: String },
}

/// Run the publish-manifest transform pipeline in place.
pub fn transform(manifest: &mut Map<String, Value>) -> Result<(), TransformError> {
    transform_required_fields(manifest)?;
    transform_bin(manifest)?;
    transform_peer_dependencies_meta(manifest);
    normalize_repository(manifest);
    Ok(())
}

/// Reject a manifest missing the registry-required `name` / `version`.
/// A field counts as missing only when it is absent or JS-falsy
/// (`null`, `false`, `0`, or `""`), so any other present value
/// (including a non-string) passes.
fn transform_required_fields(manifest: &Map<String, Value>) -> Result<(), TransformError> {
    for field in ["name", "version"] {
        if !manifest.get(field).is_some_and(is_truthy) {
            return Err(TransformError::MissingRequiredField { field });
        }
    }
    Ok(())
}

/// Normalize a string `bin` into the object form `{ <command>: <path> }`.
/// A `bin` that is already an object (or absent) is left untouched.
fn transform_bin(manifest: &mut Map<String, Value>) -> Result<(), TransformError> {
    let Some(Value::String(bin)) = manifest.get("bin") else {
        return Ok(());
    };
    let bin = bin.clone();
    let name = &manifest["name"];
    let pkg_name = name
        .as_str()
        .ok_or_else(|| TransformError::InvalidPackageName { name: name.to_string() })?;
    let command_name = normalize_bin_name(pkg_name)?;
    let mut bin_object = Map::new();
    bin_object.insert(command_name, Value::String(bin));
    manifest.insert("bin".to_string(), Value::Object(bin_object));
    Ok(())
}

/// Derive the command name a string `bin` maps to. For a scoped name
/// the scope is stripped (`@scope/foo` → `foo`); an unscoped name is
/// used verbatim. A scoped name without a `/` is invalid.
fn normalize_bin_name(name: &str) -> Result<String, TransformError> {
    if !name.starts_with('@') {
        return Ok(name.to_string());
    }
    match name.find('/') {
        Some(slash_index) => Ok(name[slash_index + 1..].to_string()),
        None => Err(TransformError::InvalidScopedPackageName { invalid_name: name.to_string() }),
    }
}

/// Default each `peerDependenciesMeta` entry's `optional` to `false`
/// when it is absent, so the published manifest always states the flag
/// explicitly.
fn transform_peer_dependencies_meta(manifest: &mut Map<String, Value>) {
    let Some(Value::Object(meta)) = manifest.get("peerDependenciesMeta") else {
        return;
    };
    let mut out = Map::with_capacity(meta.len());
    for (key, entry) in meta {
        let mut entry = match entry {
            Value::Object(map) => map.clone(),
            // A non-object entry can't carry `optional`; preserve it
            // as-is rather than fabricate a shape the user didn't write.
            other => {
                out.insert(key.clone(), other.clone());
                continue;
            }
        };
        let optional = entry
            .get("optional")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        entry.insert("optional".to_string(), Value::Bool(optional));
        out.insert(key.clone(), Value::Object(entry));
    }
    manifest.insert("peerDependenciesMeta".to_string(), Value::Object(out));
}

#[cfg(test)]
mod tests;
