use pnpm_lockfile::{
    PlatformAssetResolution,
    PlatformSelector,
    retain_platform_variants,
};

/// The platforms whose downloads a runtime's lockfile variants record.
#[derive(Debug, Default, Clone)]
pub struct VariantPlatforms {
    /// `supportedArchitectures.resolve`. `None` records every platform.
    pub resolve: Option<Vec<PlatformSelector>>,
    /// Read the downloads of a locked runtime again, since the lockfile
    /// records them for other platforms than `resolve`.
    pub refresh: bool,
}

impl VariantPlatforms {
    /// `variants` without the platforms outside `resolve`.
    #[must_use]
    pub fn retain(
        &self,
        mut variants: Vec<PlatformAssetResolution>,
    ) -> Vec<PlatformAssetResolution> {
        if let Some(resolve) = &self.resolve {
            retain_platform_variants(&mut variants, resolve);
        }
        variants
    }
}
