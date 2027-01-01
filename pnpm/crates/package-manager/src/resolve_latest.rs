//! Maturity-aware resolution of a package's `latest` dist-tag.
//!
//! `pnpm add <name>` (no version) and `pnpm update --latest` write the
//! version behind the `latest` tag into `package.json`. Resolving that tag
//! through the same picker the install uses means an active
//! `minimumReleaseAge` repoints `latest` to the newest mature version instead
//! of the raw dist-tag, so the manifest never gets a range the follow-up
//! install would reject
//! ([pnpm/pnpm#11165](https://github.com/pnpm/pnpm/issues/11165)).
//! `trustPolicy: no-downgrade` moves the tag the same way.

use crate::resolution_policy::{
    PickPolicy,
    TrustGate,
    pick_package_context,
};
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::Config;
use pnpm_network::{
    ThrottledClient,
    redact_and_sanitize,
};
use pnpm_registry::{
    PackageTag,
    PackageVersion,
};
use pnpm_resolving_npm_resolver::{
    InMemoryPackageMetaCache,
    LatestFallback,
    PackumentFetchLocker,
    PickPackageError,
    PickPackageOptions,
    RegistryPackageSpec,
    pick_registry_for_package,
    pick_trusted_package,
};
use std::{
    collections::HashMap,
    sync::Arc,
};

/// Error type of the crate-internal `LatestPicker::resolve`.
#[derive(Debug, Display, Error, Diagnostic)]
pub enum ResolveLatestError {
    #[diagnostic(transparent)]
    Pick(#[error(source)] Box<PickPackageError>),

    #[diagnostic(transparent)]
    Registry(#[error(source)] pnpm_registry::RegistryError),

    /// The packument carries no version behind the `latest` tag (nor a
    /// fallback pick), e.g. every version was unpublished.
    #[display("no version found for the latest tag")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_NO_LATEST_VERSION))]
    NoLatestVersion,

    /// The `latest` tag names a version the packument lists but whose
    /// manifest pnpm could not decode. A version that fails to decode is
    /// skipped as if the registry never served it, so without this the
    /// failure surfaces as an empty `latest` tag and points the user at
    /// the wrong thing entirely.
    ///
    /// The guidance lives in the message rather than a `help(..)`
    /// because every caller wraps this behind its own diagnostic code,
    /// which drops the inner help before it reaches the terminal.
    ///
    /// `version` and `error` reproduce registry-controlled text, so both
    /// are sanitized on the way in.
    #[display(
        "the registry served a manifest for {name}@{version} that pnpm could not read, so the version was skipped: {error}"
    )]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_UNDECODABLE_LATEST_MANIFEST))]
    UndecodableLatestManifest { name: String, version: String, error: String },
}

/// Maturity-aware picker for `latest` dist-tags (see the module docs for
/// why). One instance per command run: every [`Self::resolve`] call shares
/// the policy's single `minimumReleaseAge` cutoff instant and registries map,
/// plus one metadata cache and fetch locker whenever policy-aware resolution
/// needs the packument.
pub(crate) struct LatestPicker<'a> {
    pub(crate) dry_run: bool,
    config: &'a Config,
    http_client: &'a ThrottledClient,
    policy: PickPolicy,
    trust_gate: TrustGate,
    meta_cache: Arc<InMemoryPackageMetaCache>,
    fetch_locker: PackumentFetchLocker,
    registries: HashMap<String, String>,
}

impl<'a> LatestPicker<'a> {
    pub(crate) fn new(
        config: &'a Config,
        http_client: &'a ThrottledClient,
        (policy, trust_gate): (PickPolicy, TrustGate),
        meta_cache: Arc<InMemoryPackageMetaCache>,
        fetch_locker: PackumentFetchLocker,
    ) -> Self {
        Self {
            dry_run: false,
            config,
            http_client,
            policy,
            trust_gate,
            meta_cache,
            fetch_locker,
            registries: config
                .resolved_registries()
                .into_iter()
                .collect(),
        }
    }

    /// Resolve `package_name`'s `latest` dist-tag to a concrete version. The
    /// default online path keeps the lightweight dist-tag endpoint; maturity
    /// filtering, the trust policy, and offline modes use the install-equivalent package picker.
    pub(crate) async fn resolve(
        &self,
        package_name: &str,
    ) -> Result<Arc<PackageVersion>, ResolveLatestError> {
        let registry = pick_registry_for_package(&self.registries, package_name, None);
        if self.policy.published_by.is_none()
            && self.policy.published_by_exclude.is_none()
            && self.trust_gate.policy.is_none()
            && !self.config.network_policy().reads_cache_first()
        {
            return PackageVersion::fetch_from_registry(
                package_name,
                PackageTag::Latest,
                self.http_client,
                &registry,
                &self.config.auth_headers,
            )
            .await
            .map(Arc::new)
            .map_err(ResolveLatestError::Registry);
        }
        self.pick_latest(package_name, &registry).await
    }

    fn latest_pick_options<'b>(&'b self, registry: &'b str) -> PickPackageOptions<'b> {
        PickPackageOptions {
            registry,
            preferred_version_selectors: None,
            pick_lowest_version: false,
            // The spec already is the `latest` tag.
            include_latest_tag: false,
            current_version: None,
            blocked_versions: None,
            policy: pnpm_resolving_npm_resolver::PackagePickPolicy {
                published_by: self.policy.published_by,
                fallback_published_by: None,
                published_by_exclude: self.policy.published_by_exclude.as_ref(),
                latest_fallback: LatestFallback::NewestMajor,
                trust_policy: Some(self.config.trust_policy),
            },
            request: pnpm_resolving_npm_resolver::MetadataPickRequest {
                dry_run: self.dry_run,
                optional: false,
                refresh_metadata: false,
                metadata_max_age: None,
                update_checksums: false,
            },
        }
    }

    async fn pick_latest(
        &self,
        package_name: &str,
        registry: &str,
    ) -> Result<Arc<PackageVersion>, ResolveLatestError> {
        let spec = RegistryPackageSpec::latest_tag(package_name);

        let opts = self.latest_pick_options(registry);
        let ctx = pick_package_context(
            self.http_client,
            self.config,
            &self.policy,
            &self.meta_cache,
            &self.fetch_locker,
            // A tag names its target outright, so the offline store
            // adjustment, which only re-picks ranges, has nothing to do here.
            None,
        );

        let trust_check = self.trust_gate.pre_install_check(self.config, registry);
        let pick = pick_trusted_package(&ctx, &spec, &opts, trust_check).await
            .map_err(Box::new)
            .map_err(ResolveLatestError::Pick)?;
        if let Some(picked) = pick.picked_package {
            return Ok(picked);
        }
        let Some((version, error)) = pick.meta.latest_decode_error() else {
            return Err(ResolveLatestError::NoLatestVersion);
        };
        Err(ResolveLatestError::UndecodableLatestManifest {
            name: package_name.to_string(),
            version: redact_and_sanitize(version),
            error: redact_and_sanitize(&error),
        })
    }
}

#[cfg(test)]
mod tests;
