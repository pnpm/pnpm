use super::{
    Map,
    PackageManifest,
    PackageManifestError,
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
}

#[cfg(test)]
mod tests;
