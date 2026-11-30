//! A tool's entry in the registry, and the fields that apply to one version
//! on one platform.
//!
//! An entry is kept as the map the registry's YAML holds, because its two
//! kinds of override replace fields by name:
//!
//! - `version_overrides` holds the fields of a range of versions;
//! - `overrides` holds the fields of an operating system, an architecture,
//!   or a C library.

use derive_more::{
    Display,
    Error,
};
use serde_json::{
    Map,
    Value,
};

use crate::expression::{
    ExpressionError,
    VersionContext,
    evaluate,
};

/// Why an entry could not be read.
#[derive(Debug, Display, Error, Clone, PartialEq, Eq)]
pub enum EntryError {
    /// The document is not YAML, or holds no tool.
    #[display("the registry document holds no tool")]
    Empty,
    /// A `version_constraint` could not be evaluated.
    Constraint(#[error(source)] ExpressionError),
}

/// The fields of a tool, of one of its versions, or of one of its versions
/// on one platform.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry(Map<String, Value>);

impl Entry {
    /// The first tool of a registry document: `packages: [<tool>, ...]`.
    pub fn parse(yaml: &str) -> Result<Self, EntryError> {
        let document = serde_saphyr::from_str::<Value>(yaml).map_err(|_| EntryError::Empty)?;
        Self::from_document(document)
    }

    fn from_document(mut document: Value) -> Result<Self, EntryError> {
        let first = document
            .get_mut("packages")
            .and_then(Value::as_array_mut)
            .filter(|tools| !tools.is_empty())
            .map(|tools| tools.swap_remove(0));
        match first {
            Some(Value::Object(fields)) => Ok(Self(fields)),
            _ => Err(EntryError::Empty),
        }
    }

    /// An entry from the fields of one tool.
    #[cfg(test)]
    #[must_use]
    pub fn from_fields(fields: Map<String, Value>) -> Self {
        Self(fields)
    }

    /// The text of `field`.
    #[must_use]
    pub fn text(&self, field: &str) -> Option<&str> {
        self.0.get(field).and_then(Value::as_str)
    }

    /// Whether `field` is `true`.
    #[must_use]
    pub fn flag(&self, field: &str) -> bool {
        self.0
            .get(field)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// The value of `field`.
    #[must_use]
    pub fn value(&self, field: &str) -> Option<&Value> {
        self.0.get(field)
    }

    /// The items of the list `field`.
    pub fn items(&self, field: &str) -> impl Iterator<Item = &Value> {
        self.0
            .get(field)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    }

    /// The fields that apply to the version with the release tag `version`.
    ///
    /// The entry's own `version_constraint` is tried first, then each item
    /// of `version_overrides` in order. The first that holds decides. An
    /// item that names a `version_prefix` applies only to tags that have it.
    pub fn for_version(&self, version: &str) -> Result<Self, EntryError> {
        let mut fields = self.0.clone();
        let overrides = fields.remove("version_overrides");
        let Some(constraint) = fields.get("version_constraint") else {
            return Ok(Self(fields));
        };
        let prefix = fields
            .get("version_prefix")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if holds(constraint, context(version, prefix))? {
            return Ok(Self(fields));
        }
        let overrides = overrides
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        for item in overrides.filter_map(Value::as_object) {
            if override_holds(item, version, prefix)? {
                overlay(&mut fields, item, &["version_constraint"]);
                break;
            }
        }
        Ok(Self(fields))
    }

    /// `version` as an expression or a template of this entry reads it:
    /// `SemVer` is the tag without the entry's `version_prefix`.
    #[must_use]
    pub fn version_context<'a>(&self, version: &'a str) -> VersionContext<'a> {
        context(version, self.text("version_prefix").unwrap_or_default())
    }

    /// The fields with the first item of `overrides` that `applies` laid over
    /// them. The item's conditions are not fields.
    #[must_use]
    pub fn with_first_override(&self, applies: impl Fn(&Map<String, Value>) -> bool) -> Self {
        let mut fields = self.0.clone();
        let overrides = fields.remove("overrides");
        let overrides = overrides
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten();
        let matching = overrides.filter_map(Value::as_object).find(|item| applies(item));
        if let Some(item) = matching {
            let replacements = merged_replacements(&fields, item);
            overlay(&mut fields, item, &["goos", "goarch", "envs", "variants"]);
            fields.extend(replacements.map(|merged| ("replacements".to_string(), merged)));
        }
        Self(fields)
    }

    /// Whether an item of `overrides` names a C library.
    #[must_use]
    pub fn names_libc(&self) -> bool {
        self.items("overrides")
            .find_map(|item| item.get("variants"))
            .is_some()
    }
}

fn context<'a>(version: &'a str, prefix: &str) -> VersionContext<'a> {
    VersionContext { version, semver: version.strip_prefix(prefix).unwrap_or(version) }
}

/// Whether an item of `version_overrides` applies to the tag `version`.
/// `prefix` is the entry's own `version_prefix`, which the item may replace.
fn override_holds(
    item: &Map<String, Value>,
    version: &str,
    prefix: &str,
) -> Result<bool, EntryError> {
    let prefix = item
        .get("version_prefix")
        .and_then(Value::as_str)
        .unwrap_or(prefix);
    if !version.starts_with(prefix) {
        return Ok(false);
    }
    match item.get("version_constraint") {
        Some(constraint) => holds(constraint, context(version, prefix)),
        None => Ok(false),
    }
}

/// A constraint is an expression, or a YAML boolean.
fn holds(constraint: &Value, context: VersionContext<'_>) -> Result<bool, EntryError> {
    match constraint {
        Value::Bool(result) => Ok(*result),
        Value::String(expression) => evaluate(expression, context).map_err(EntryError::Constraint),
        _ => Ok(false),
    }
}

fn overlay(fields: &mut Map<String, Value>, item: &Map<String, Value>, skipped: &[&str]) {
    for (name, value) in item {
        if !skipped.contains(&name.as_str()) {
            fields.insert(name.clone(), value.clone());
        }
    }
}

/// An override's `replacements` add to the entry's and do not replace them.
fn merged_replacements(fields: &Map<String, Value>, item: &Map<String, Value>) -> Option<Value> {
    let added = item.get("replacements")?.as_object()?;
    let mut merged = fields
        .get("replacements")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    merged.extend(
        added
            .iter()
            .map(|(name, value)| (name.clone(), value.clone())),
    );
    Some(Value::Object(merged))
}

#[cfg(test)]
mod tests;
