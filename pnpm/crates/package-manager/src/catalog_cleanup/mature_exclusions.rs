//! Finds the exact versions in `minimumReleaseAgeExclude` that pass the age
//! check without their entry.

use super::recorded_version;
use crate::{
    build_resolution_verifiers,
    install_http_client,
};
use futures_util::future::join_all;
use pnpm_config::{
    Config,
    TrustPolicy,
    version_policy::{
        PackageVersionPolicy,
        exact_version_policy,
    },
};
use pnpm_lockfile::{
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    PkgName,
};
use pnpm_resolving_resolver_base::{
    ResolutionVerification,
    ResolutionVerifier,
    VerifyCtx,
};
use pnpm_workspace_manifest_writer::ResolvedPackageVersions;
use std::sync::Arc;

/// The locked packages an exact-version exclusion covers.
pub(super) struct ExcludedPackages {
    policy: Option<PackageVersionPolicy>,
    packages: Vec<ExcludedPackage>,
}

#[derive(PartialEq)]
struct ExcludedPackage {
    name: PkgName,
    version: String,
    registry_name: Option<String>,
    resolution: LockfileResolution,
}

impl ExcludedPackages {
    pub(super) fn new(config: &Config) -> Self {
        let checks_age = config.minimum_release_age_exclude_prune
            && config.resolved_minimum_release_age().is_some();
        let policy = config.minimum_release_age_exclude
            .as_deref()
            .filter(|_| checks_age)
            .and_then(exact_version_policy);
        Self { policy, packages: Vec::new() }
    }

    pub(super) const fn is_active(&self) -> bool {
        self.policy.is_some()
    }

    pub(super) fn record<'a>(
        &mut self,
        packages: impl IntoIterator<Item = (&'a PackageKey, &'a PackageMetadata)>,
    ) {
        let Some(policy) = &self.policy else { return };
        for (key, metadata) in packages {
            let Some(version) = recorded_version(key) else { continue };
            if !policy.matches_version(&key.name.to_string(), &version) {
                continue;
            }
            let package = ExcludedPackage {
                name: key.name.clone(),
                version,
                registry_name: key.suffix
                    .registry_qualified()
                    .map(|(registry_name, _)| registry_name.to_string()),
                resolution: metadata.resolution.clone(),
            };
            if !self.packages.contains(&package) {
                self.packages.push(package);
            }
        }
    }

    /// The versions proven old enough. A version that cannot be dated is left
    /// out, and so is one that any of its registries published too recently.
    pub(super) async fn mature_versions(self, config: &Config) -> ResolvedPackageVersions {
        let mut mature = ResolvedPackageVersions::new();
        if self.packages.is_empty() {
            return mature;
        }
        let Some(verifiers) = age_verifiers(config) else { return mature };
        let verdicts = join_all(
            self.packages
                .iter()
                .map(|package| package.is_mature(&verifiers)),
        )
        .await;
        let (passed, failed): (Vec<_>, Vec<_>) = self.packages
            .iter()
            .zip(verdicts)
            .partition(|(_, is_mature)| *is_mature);
        for (package, _) in passed {
            mature
                .entry(package.name.to_string())
                .or_default()
                .insert(package.version.clone());
        }
        for (package, _) in failed {
            if let Some(versions) = mature.get_mut(&package.name.to_string()) {
                versions.remove(&package.version);
            }
        }
        mature.retain(|_, versions| !versions.is_empty());
        mature
    }
}

impl ExcludedPackage {
    async fn is_mature(&self, verifiers: &[Arc<dyn ResolutionVerifier>]) -> bool {
        let ctx = VerifyCtx {
            name: &self.name,
            version: &self.version,
            registry_name: self.registry_name.as_deref(),
        };
        for verifier in verifiers {
            // A verifier passes a resolution it does not check, which proves nothing.
            if !verifier.might_verify(&self.resolution, ctx)
                || !matches!(
                    verifier.verify(&self.resolution, ctx).await,
                    ResolutionVerification::Ok,
                )
            {
                return false;
            }
        }
        true
    }
}

/// The install's own age check, without the exclusions and with a missing
/// publication time as a failure. The lookups are optional work after a
/// finished install, so they are not retried.
fn age_verifiers(config: &Config) -> Option<Vec<Arc<dyn ResolutionVerifier>>> {
    let mut config = config.clone();
    config.minimum_release_age_exclude = None;
    config.minimum_release_age_ignore_missing_time = false;
    config.trust_policy = TrustPolicy::Off;
    config.fetch_retries = 0;
    for options in config.registry_options_by_url.values_mut() {
        options.missing_time = None;
    }
    let http_client = install_http_client(&config)
        .inspect_err(|error| {
            tracing::debug!(%error, "could not check the age of excluded releases");
        })
        .ok()?;
    build_resolution_verifiers(&config, Arc::new(http_client), None, None, None, None, None)
        .inspect_err(|error| {
            tracing::debug!(%error, "could not check the age of excluded releases");
        })
        .ok()
}

#[cfg(test)]
mod tests;
