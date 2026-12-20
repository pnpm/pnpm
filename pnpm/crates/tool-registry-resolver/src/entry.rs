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
use pnpm_resolving_resolver_base::ReleaseToolEntry;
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
    /// A `version_constraint` or a `version_filter` could not be evaluated.
    Constraint(#[error(source)] ExpressionError),
}

/// Where a repository's versions are listed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VersionSource {
    GithubRelease,
    GithubTag,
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

    /// The entry of a tool that no registry lists: every release of the
    /// repository `<owner>/<repo>` is a version of it. `described` is what
    /// `ghReleaseTools` says about the repository. Its downloads stay the
    /// assets of the repository's releases.
    #[must_use]
    pub fn for_repository(repository: &str, described: Option<&ReleaseToolEntry>) -> Self {
        let (owner, name) = repository.split_once('/').unwrap_or_default();
        let mut fields = match described.map(serde_json::to_value) {
            Some(Ok(Value::Object(fields))) => fields,
            _ => Map::new(),
        };
        fields.insert("type".to_string(), Value::from("github_release"));
        fields.insert("repo_owner".to_string(), Value::from(owner));
        fields.insert("repo_name".to_string(), Value::from(name));
        Self(fields)
    }

    /// An entry from the fields of one tool.
    #[cfg(test)]
    #[must_use]
    pub fn from_fields(fields: Map<String, Value>) -> Self {
        Self(fields)
    }

    #[must_use]
    pub fn text(&self, field: &str) -> Option<&str> {
        self.0.get(field).and_then(Value::as_str)
    }

    #[must_use]
    pub fn flag(&self, field: &str) -> bool {
        self.0
            .get(field)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    #[must_use]
    pub fn value(&self, field: &str) -> Option<&Value> {
        self.0.get(field)
    }

    pub fn items(&self, field: &str) -> impl Iterator<Item = &Value> {
        self.0
            .get(field)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    }

    /// What reads the release tag `tag`, or `None` when the tag is not a
    /// version of the tool.
    ///
    /// The entry's own `version_prefix` and `version_constraint` are tried
    /// first, then each item of `version_overrides` in order. The first
    /// whose prefix the tag has and whose constraint holds decides.
    pub fn tag_rule(&self, tag: &str) -> Result<Option<TagRule<'_>>, EntryError> {
        let prefix = self.text("version_prefix").unwrap_or_default();
        let own = match self.0.get("version_constraint") {
            Some(constraint) => tag.starts_with(prefix) && holds(constraint, context(tag, prefix))?,
            None => tag.starts_with(prefix),
        };
        if own {
            return Ok(Some(TagRule { entry: self, item: None }));
        }
        for item in self.items("version_overrides").filter_map(Value::as_object) {
            if override_holds(item, tag, prefix)? {
                return Ok(Some(TagRule { entry: self, item: Some(item) }));
            }
        }
        Ok(None)
    }

    /// Every `version_prefix` a tag of the tool can have: the entry's own,
    /// then those of its `version_overrides`.
    pub fn version_prefixes(&self) -> Vec<&str> {
        let own = self.text("version_prefix").unwrap_or_default();
        let overriding = self
            .items("version_overrides")
            .filter_map(|item| item.get("version_prefix")?.as_str());
        let mut prefixes = vec![own];
        for prefix in overriding {
            if !prefixes.contains(&prefix) {
                prefixes.push(prefix);
            }
        }
        prefixes
    }

    /// The fields that apply to the version with the release tag `tag`:
    /// those of its [`TagRule`], or the entry's own when it has none.
    pub fn for_version(&self, tag: &str) -> Result<Self, EntryError> {
        let item = self.tag_rule(tag)?.and_then(|rule| rule.item);
        let mut fields = self.0.clone();
        fields.remove("version_overrides");
        if let Some(item) = item {
            overlay(&mut fields, item, &["version_constraint"]);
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

    /// Where the repository's versions come from: its tags when
    /// `version_source` is `github_tag`, and its GitHub releases otherwise.
    #[must_use]
    pub fn version_source(&self) -> VersionSource {
        match self.text("version_source") {
            Some("github_tag") => VersionSource::GithubTag,
            _ => VersionSource::GithubRelease,
        }
    }

    /// Whether this entry (or any of its platform overrides) downloads from
    /// GitHub Release assets.
    #[must_use]
    pub fn uses_release_assets(&self) -> bool {
        self.text("type") == Some("github_release")
            || self
                .items("overrides")
                .any(|item| item.get("type").and_then(Value::as_str) == Some("github_release"))
    }

    /// Whether an item of `overrides` names a C library.
    #[must_use]
    pub fn names_libc(&self) -> bool {
        self.items("overrides")
            .find_map(|item| item.get("variants"))
            .is_some()
    }
}

/// The entry's own fields, or the item of `version_overrides` laid over
/// them, as they read one release tag.
#[derive(Debug, Clone, Copy)]
pub struct TagRule<'a> {
    entry: &'a Entry,
    item: Option<&'a Map<String, Value>>,
}

impl<'a> TagRule<'a> {
    fn value(&self, field: &str) -> Option<&'a Value> {
        let own = self.item.and_then(|item| item.get(field));
        own.or_else(|| self.entry.0.get(field))
    }

    #[must_use]
    pub fn text(&self, field: &str) -> Option<&'a str> {
        self.value(field).and_then(Value::as_str)
    }

    /// `false` for a version the registry says has no download.
    #[must_use]
    pub fn is_installable(&self) -> bool {
        let has_no_asset = self
            .value("no_asset")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_message = self
            .text("error_message")
            .is_some_and(|message| !message.is_empty());
        !has_no_asset && !has_message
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
