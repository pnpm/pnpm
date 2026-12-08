use std::{
    fmt,
    time::Duration,
};

use pnpm_version_policy::{
    PackageVersionPolicy,
    create_package_version_policy,
};

use pnpr_error::RegistryError;

/// An upstream's `minimumReleaseAge`: npm versions it published more
/// recently than [`Self::minimum_age`] are hidden from the documents pnpr
/// serves for it, and their tarballs are refused.
#[derive(Clone)]
pub struct ReleaseAgePolicy {
    /// How long ago a version must have been published to be served.
    pub minimum_age: Duration,
    exclude: PackageVersionPolicy,
    exclude_patterns: Vec<String>,
}

impl ReleaseAgePolicy {
    /// Build the policy of upstream `registry`. `exclude_patterns` use the
    /// pnpm `minimumReleaseAgeExclude` syntax.
    pub fn new(
        registry: &str,
        minimum_age: Duration,
        exclude_patterns: Vec<String>,
    ) -> Result<Self, RegistryError> {
        let exclude = create_package_version_policy(&exclude_patterns)
            .map_err(|err| RegistryError::InvalidConfig {
                reason: format!(
                    "upstream {registry:?} has an invalid minimumReleaseAgeExclude entry: {err}",
                ),
            })?;
        Ok(Self { minimum_age, exclude, exclude_patterns })
    }

    /// Whether the exclusions exempt every version of `package`.
    #[must_use]
    pub fn exempts_package(&self, package: &str) -> bool {
        self.exclude.covers_every_version(package)
    }

    /// Whether the exclusions exempt `version` of `package`.
    #[must_use]
    pub fn exempts(&self, package: &str, version: &str) -> bool {
        self.exclude.matches_version(package, version)
    }

    /// A string that differs between two policies that can filter a
    /// document differently.
    #[must_use]
    pub fn fingerprint(&self) -> String {
        let mut fingerprint = self.minimum_age.as_nanos().to_string();
        // Length-prefixed, so no pattern reads as a separator.
        for pattern in &self.exclude_patterns {
            fingerprint.push('\0');
            fingerprint.push_str(&pattern.len().to_string());
            fingerprint.push(':');
            fingerprint.push_str(pattern);
        }
        fingerprint
    }
}

impl fmt::Debug for ReleaseAgePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReleaseAgePolicy")
            .field("minimum_age", &self.minimum_age)
            .field("exclude", &self.exclude_patterns)
            .finish()
    }
}
