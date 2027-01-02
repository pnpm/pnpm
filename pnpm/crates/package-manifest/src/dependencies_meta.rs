use super::{
    PackageManifest,
    PackageManifestError,
};
use serde_json::{
    Map,
    Value,
};

const DEPENDENCIES_META: &str = "dependenciesMeta";
const INJECTED: &str = "injected";

impl PackageManifest {
    /// Set `dependenciesMeta.<name>.tool` to `true`, keeping the other flags
    /// of `name`.
    pub fn mark_tool(&mut self, name: &str) -> Result<(), PackageManifestError> {
        let meta = self.value
            .as_object_mut()
            .ok_or_else(|| {
                PackageManifestError::InvalidAttribute(
                    "the manifest should be an object".to_string(),
                )
            })?
            .entry(DEPENDENCIES_META)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| {
                PackageManifestError::InvalidAttribute(
                    "dependenciesMeta should be an object".to_string(),
                )
            })?;
        meta.entry(name)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or_else(|| {
                PackageManifestError::InvalidAttribute(format!(
                    "dependenciesMeta.{name} should be an object",
                ))
            })?
            .insert("tool".to_string(), Value::Bool(true));
        Ok(())
    }

    /// Whether `dependenciesMeta.<name>.tool` is `true`.
    #[must_use]
    pub fn marks_tool(&self, name: &str) -> bool {
        self.value
            .get(DEPENDENCIES_META)
            .and_then(|meta| meta.get(name))
            .and_then(|entry| entry.get("tool"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Remove `dependenciesMeta.<name>.tool`, keeping the other flags of
    /// `name`. The entry of `name` goes once it holds none, and
    /// `dependenciesMeta` once it holds no entry.
    pub fn unmark_tool(&mut self, name: &str) {
        let Some(manifest) = self.value.as_object_mut() else { return };
        let Some(meta) = manifest.get_mut(DEPENDENCIES_META).and_then(Value::as_object_mut) else {
            return;
        };
        let Some(entry) = meta.get_mut(name).and_then(Value::as_object_mut) else { return };
        entry.shift_remove("tool");
        if entry.is_empty() {
            meta.shift_remove(name);
        }
        if meta.is_empty() {
            manifest.shift_remove(DEPENDENCIES_META);
        }
    }
}

/// Whether a `dependenciesMeta` entry of `manifest` sets `injected`.
#[must_use]
pub fn has_injected_markers(manifest: &Value) -> bool {
    manifest
        .get(DEPENDENCIES_META)
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::values)
        .any(is_marked_injected)
}

fn is_marked_injected(entry: &Value) -> bool {
    entry.get(INJECTED) == Some(&Value::Bool(true))
}

/// Remove every `dependenciesMeta.<name>.injected` that is `true` from
/// `manifest`, keeping the other flags. What is left empty by it goes too.
/// A manifest without [`has_injected_markers`] stays as it is.
pub fn remove_injected_markers(manifest: &mut Value) {
    if !has_injected_markers(manifest) {
        return;
    }
    let Some(manifest) = manifest.as_object_mut() else { return };
    let Some(meta) = manifest.get_mut(DEPENDENCIES_META).and_then(Value::as_object_mut) else {
        return;
    };
    meta.retain(|_, entry| {
        if !is_marked_injected(entry) {
            return true;
        }
        entry
            .as_object_mut()
            .is_some_and(|flags| {
                flags.shift_remove(INJECTED);
                !flags.is_empty()
            })
    });
    if meta.is_empty() {
        manifest.shift_remove(DEPENDENCIES_META);
    }
}

#[cfg(test)]
mod tests;
