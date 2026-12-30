//! Finds the exact versions in `minimumReleaseAgeExclude` that pass the age
//! check without their entry.

use super::lockfile_versions::recorded_version;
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
};
use pnpm_resolving_resolver_base::{
    ResolutionVerification,
    ResolutionVerifier,
    VerifyCtx,
};
use pnpm_workspace_manifest_writer::ResolvedPackageVersions;
use std::{
    collections::HashMap,
    sync::Arc,
};

/// What a prune does with an exact version that passes the age check without
/// its entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatureExclusions {
    Prune,
    /// For a frozen install. Its result must not depend on the current date.
    Keep,
}

impl MatureExclusions {
    #[must_use]
    pub const fn for_install(frozen: bool) -> Self {
        if frozen { Self::Keep } else { Self::Prune }
    }
}

/// The locked packages an exact-version exclusion covers.
pub(super) struct ExcludedPackages {
    policy: Option<PackageVersionPolicy>,
    /// Lockfiles can record different resolutions under one key.
    packages: HashMap<PackageKey, Vec<LockfileResolution>>,
}

impl ExcludedPackages {
    pub(super) fn new(config: &Config, mature: MatureExclusions) -> Self {
        let checks_age = match mature {
            MatureExclusions::Prune => {
                config.minimum_release_age_exclude_prune
                    && config.resolved_minimum_release_age().is_some()
            }
            MatureExclusions::Keep => false,
        };
        let policy = config.minimum_release_age_exclude
            .as_deref()
            .filter(|_| checks_age)
            .and_then(exact_version_policy);
        Self { policy, packages: HashMap::new() }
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
            let resolutions = self.packages.entry(key.clone()).or_default();
            if !resolutions.contains(&metadata.resolution) {
                resolutions.push(metadata.resolution.clone());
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
                .flat_map(|(key, resolutions)| {
                    resolutions
                        .iter()
                        .map(move |resolution| (key, resolution))
                })
                .map(async |(key, resolution)| (key, is_mature(key, resolution, &verifiers).await)),
        )
        .await;
        let (passed, failed): (Vec<_>, Vec<_>) =
            verdicts.into_iter().partition(|(_, is_mature)| *is_mature);
        for (key, _) in passed {
            mature
                .entry(key.name.to_string())
                .or_default()
                .extend(recorded_version(key));
        }
        for (key, _) in failed {
            if let (Some(versions), Some(version)) =
                (mature.get_mut(&key.name.to_string()), recorded_version(key))
            {
                versions.remove(&version);
            }
        }
        mature.retain(|_, versions| !versions.is_empty());
        mature
    }
}

async fn is_mature(
    key: &PackageKey,
    resolution: &LockfileResolution,
    verifiers: &[Arc<dyn ResolutionVerifier>],
) -> bool {
    let Some(version) = recorded_version(key) else { return false };
    let ctx = VerifyCtx {
        name: &key.name,
        version: &version,
        registry_name: key.suffix.registry_qualified().map(|(registry_name, _)| registry_name),
    };
    for verifier in verifiers {
        // A verifier passes a resolution it does not check, which proves nothing.
        if !verifier.might_verify(resolution, ctx)
            || !matches!(verifier.verify(resolution, ctx).await, ResolutionVerification::Ok)
        {
            return false;
        }
    }
    true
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
