use super::{
    PickFromRegistryOptions,
    PickedFromRegistry,
    RegistryMetadataClient,
    RegistryMetadataFormat,
    RegistryPick,
    pick_from_registry_with_guard,
    resolution_result::trust_check_for_pick,
    warn_once_on_trust_downgrade_fallback,
    workspace_pick::no_matching_version,
};
use crate::{
    MAX_PNPR_FORMAT_RELEASE_AGE_MINUTES,
    MetadataCachePolicy,
    OfflineStoreView,
    PickPackageError,
    TrustCheckOptions,
    pick_package::PackageMetaCache,
    pick_package_from_meta::RegistryPackageSpec,
};
use jiff::Timestamp;
use pnpm_lockfile::{
    RegistryOptions,
    RegistryServerType,
    registry_server_type,
};
use pnpm_resolving_resolver_base::{
    ResolveError,
    ResolveOptions,
    WantedDependency,
    allow_missing_release_time,
    lag_minutes,
};
use pnpm_version_policy::PolicyMatch;
use std::collections::BTreeMap;

/// The pick every registry-backed resolver makes, under the release and
/// trust policies of its [`ResolveOptions`].
pub(crate) struct RegistryPicker<'a, Cache: PackageMetaCache> {
    pub metadata: &'a RegistryMetadataClient<Cache>,
    pub format: &'a RegistryMetadataFormat,
    pub cache_policy: MetadataCachePolicy,
    pub store_view: Option<&'a OfflineStoreView>,
}

impl<Cache: PackageMetaCache> RegistryPicker<'_, Cache> {
    /// [`Self::pick`] for a dependency only the registry can satisfy. Having
    /// no matching version is an error, and a trust fallback is warned about.
    pub(crate) async fn pick_matching(
        &self,
        wanted_dependency: &WantedDependency,
        registry: &str,
        spec: &RegistryPackageSpec,
        opts: &ResolveOptions,
    ) -> Result<PickedFromRegistry, ResolveError> {
        let optional = wanted_dependency.optional.unwrap_or(false);
        match self.pick(registry, spec, opts, optional).await? {
            RegistryPick::Picked(picked) => {
                warn_once_on_trust_downgrade_fallback(
                    &self.metadata.http_client,
                    &spec.name,
                    &picked,
                );
                Ok(picked)
            }
            RegistryPick::NoMatchingVersion(meta) => {
                Err(no_matching_version(wanted_dependency, registry, &meta))
            }
        }
    }

    /// The caller warns about a trust fallback once it knows the pick stands
    /// (see [`warn_once_on_trust_downgrade_fallback`]). A window
    /// [`check_pnpr_trust_window`] refuses is an error.
    pub(super) async fn pick(
        &self,
        registry: &str,
        spec: &RegistryPackageSpec,
        opts: &ResolveOptions,
        optional: bool,
    ) -> Result<RegistryPick, ResolveError> {
        let trust_check = self.trust_check(registry, &spec.name, opts)?;
        let selectors = crate::preferred_overlay::preferred_selectors(opts, &spec.name);
        let base_selectors = selectors.as_deref();
        let ctx = self.metadata.pick_context(self.format, self.cache_policy, self.store_view);
        let pick_opts = PickFromRegistryOptions::new(
            registry,
            spec,
            opts,
            base_selectors,
            optional,
            trust_check,
        );
        let picked = pick_from_registry_with_guard(&ctx, pick_opts).await?;
        if let RegistryPick::Picked(picked) = &picked {
            crate::preferred_overlay::warn_once_on_held_back_update(
                opts,
                spec,
                base_selectors,
                &picked.meta,
                &picked.version.version.to_string(),
            );
        }
        Ok(picked)
    }

    fn trust_check<'o>(
        &self,
        registry: &str,
        name: &str,
        opts: &'o ResolveOptions,
    ) -> Result<Option<TrustCheckOptions<'o>>, PickPackageError> {
        let registry_options = &self.format.registry_options_by_url;
        let trust_check = trust_check_for_pick(
            opts,
            allow_missing_release_time(
                Some(registry_options),
                registry,
                self.cache_policy.ignore_missing_time_field,
            ),
            self.metadata.http_client.warning_handler(),
        );
        let package = PnprPackage { registry, name };
        check_pnpr_trust_window(registry_options, package, trust_check.as_ref(), Timestamp::now())?;
        Ok(trust_check)
    }
}

/// A package and the registry it is picked from.
#[derive(Clone, Copy)]
pub(super) struct PnprPackage<'a> {
    pub registry: &'a str,
    pub name: &'a str,
}

/// Refuse a `trustPolicyIgnoreAfter` window that counts back from
/// `referenceTime` when pnpr's own package document cannot date it,
/// before reading one from the registry. The document dates versions only
/// within 30 days of the package's last publish, and the fixed time's lag
/// behind `clock` moves the window that far further back. A window that
/// counts back from the current time is not refused, and neither is a
/// package `trustPolicyExclude` exempts at every version.
pub(super) fn check_pnpr_trust_window(
    registry_options: &BTreeMap<String, RegistryOptions>,
    package: PnprPackage<'_>,
    trust_check: Option<&TrustCheckOptions<'_>>,
    clock: Timestamp,
) -> Result<(), PickPackageError> {
    let Some(trust_check) = trust_check else {
        return Ok(());
    };
    let (Some(ignore_after), Some(now)) =
        (trust_check.trust_policy_ignore_after_minutes, trust_check.now)
    else {
        return Ok(());
    };
    let exempt = trust_check.trust_policy_exclude.is_some_and(|exclude| {
        matches!(exclude.matches(package.name), PolicyMatch::AnyVersion)
    });
    let is_pnpr =
        registry_server_type(registry_options, package.registry) == Some(RegistryServerType::Pnpr);
    let minutes = ignore_after.saturating_add(lag_minutes(now, clock));
    if is_pnpr && !exempt && minutes >= MAX_PNPR_FORMAT_RELEASE_AGE_MINUTES {
        return Err(PickPackageError::UnsupportedTrustPolicyIgnoreAfter {
            minutes,
            registry: pnpm_network::redact_url_for_display(package.registry),
        });
    }
    Ok(())
}
