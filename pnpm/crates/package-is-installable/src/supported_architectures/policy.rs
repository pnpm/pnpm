use super::SupportedPlatform;
use serde::{
    Deserialize,
    Serialize,
};

/// Independent lockfile coverage, required tool variants, and local downloads.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchitecturePolicy {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolve: Option<Vec<SupportedPlatform>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch: Option<Vec<SupportedPlatform>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<Vec<SupportedPlatform>>,
}

impl ArchitecturePolicy {
    pub(super) fn validate(&self) -> Result<(), String> {
        let covered = self.resolve.as_deref().map(SupportedPlatform::expand);
        for (field, targets) in
            [("resolve", &self.resolve), ("fetch", &self.fetch), ("required", &self.required)]
        {
            if targets.as_ref().is_some_and(Vec::is_empty) {
                return Err(format!(
                    "supportedArchitectures.{field} must name at least one platform",
                ));
            }
        }
        let Some(covered) = covered else { return Ok(()) };
        for (field, targets) in [("fetch", &self.fetch), ("required", &self.required)] {
            let Some(targets) = targets else { continue };
            let named = SupportedPlatform::expand(targets);
            if let Some(target) = named
                .iter()
                .find(|target| !covered.contains(target))
            {
                return Err(format!(
                    "supportedArchitectures.{field} target {target} is outside supportedArchitectures.resolve",
                ));
            }
        }
        Ok(())
    }
}
