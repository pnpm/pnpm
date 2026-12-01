use crate::ResolveError;
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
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
    /// `offline`: a refresh fails rather than reading the downloads.
    pub offline: bool,
}

/// A locked runtime's downloads have to be read again for the changed
/// platforms, which needs the network.
#[derive(Debug, Display, Error, Diagnostic)]
#[display(
    "Cannot read the {runtime} {version} downloads for the changed supportedArchitectures.resolve platforms while offline"
)]
#[diagnostic(code(ERR_PNPM_NO_OFFLINE_RUNTIME_RESOLUTION))]
pub struct OfflineRuntimeRefreshError {
    pub runtime: String,
    pub version: String,
}

impl VariantPlatforms {
    /// Whether the downloads of `runtime` locked at `version` are read again.
    ///
    /// # Errors
    ///
    /// [`OfflineRuntimeRefreshError`] when they have to be read again offline.
    pub fn refreshes(&self, runtime: &str, version: &str) -> Result<bool, ResolveError> {
        if self.refresh && self.offline {
            return Err(Box::new(OfflineRuntimeRefreshError {
                runtime: runtime.to_string(),
                version: version.to_string(),
            }));
        }
        Ok(self.refresh)
    }

    /// `variants` without the platforms outside `resolve`.
    #[must_use]
    pub fn retain(&self, variants: Vec<PlatformAssetResolution>) -> Vec<PlatformAssetResolution> {
        self.retain_named(variants, PlatformSelector::clone)
    }

    /// [`Self::retain`] for variants whose targets name a CPU differently
    /// from `supportedArchitectures`: `target_name` spells each `resolve`
    /// platform as the targets do.
    #[must_use]
    pub fn retain_named(
        &self,
        mut variants: Vec<PlatformAssetResolution>,
        target_name: impl Fn(&PlatformSelector) -> PlatformSelector,
    ) -> Vec<PlatformAssetResolution> {
        if let Some(resolve) = &self.resolve {
            let named: Vec<_> = resolve
                .iter()
                .map(target_name)
                .collect();
            retain_platform_variants(&mut variants, &named);
        }
        variants
    }
}
