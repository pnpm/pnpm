use super::{
    PackageManifest,
    PackageManifestError,
};
use serde_json::{
    Map,
    Value,
};

const DEPENDENCIES_META: &str = "dependenciesMeta";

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

#[cfg(test)]
mod tests;
