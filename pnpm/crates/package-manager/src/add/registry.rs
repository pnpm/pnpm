use super::{
    AddError,
    AddOptions,
    AddResolveInputs,
    install::LockedVersions,
    range_style::SaveRangeStyle,
    types::catalog_specifier,
};
use crate::{
    resolution_policy::{
        PickPolicy,
        TrustGate,
        pick_package_context,
    },
    resolve_latest::LatestPicker,
};
use pnpm_config::Config;
use pnpm_lockfile::PkgName;
use pnpm_package_manifest::PackageManifest;
use pnpm_registry::PackageVersion;
use pnpm_resolving_npm_resolver::{
    LatestFallback,
    PickPackageOptions,
    RegistryPackageSpec,
    calc_version_range,
    parse_bare_specifier,
    pick_registry_for_package,
    pick_trusted_package,
};
use pnpm_resolving_resolver_base::VersionSelectors;
use std::sync::Arc;

/// The range a brand-new dependency is saved with: its `latest` version
/// under the configured range style.
pub(super) async fn pick_latest_range(
    package_name: &str,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<String, AddError> {
    if needs_types_metadata(inputs.add, package_name) {
        return resolve_explicit_registry_spec(
            RegistryRequest::checked(package_name, "latest", inputs)?,
            PreviousDeclaration::default(),
            manifest,
            inputs,
        )
        .await?
        .map(|picked| picked.range)
        .ok_or_else(|| AddError::ResolveLatest {
            name: package_name.to_string(),
            error: crate::resolve_latest::ResolveLatestError::NoLatestVersion,
        });
    }
    let config = inputs.add.config;
    let latest = inputs.resolution.latest_picker
        .get_or_try_init(|| {
            std::future::ready(
                PickPolicy::from_config_at(config, inputs.resolution.started_at)
                    .map_err(AddError::MinimumReleaseAgeExclude)
                    .and_then(|policy| Ok((policy, add_trust_gate(inputs)?)))
                    .map(|policies| {
                        LatestPicker::new(
                            config,
                            inputs.add.http_client,
                            policies,
                            Arc::clone(&inputs.resolution.meta_cache),
                            Arc::clone(&inputs.resolution.fetch_locker),
                        )
                    }),
            )
        })
        .await?
        .resolve(package_name)
        .await
        .map_err(|error| AddError::ResolveLatest { name: package_name.to_string(), error })?;
    Ok(calc_version_range(&latest.version, None, None, inputs.add.range_spec_style.style()))
}
/// A registry specifier resolved to a concrete version, and the manifest
/// range that records it.
pub(super) struct PickedRange {
    pub(super) range: String,
    pub(super) version: String,
}
/// A registry specifier to resolve, and the trust gate its pick passes.
pub(super) struct RegistryRequest<'a> {
    pub(super) package_name: &'a str,
    pub(super) spec: &'a str,
    pub(super) trust_gate: TrustGate,
}
impl<'a> RegistryRequest<'a> {
    /// A request the configured `trustPolicy` applies to.
    pub(super) fn checked(
        package_name: &'a str,
        spec: &'a str,
        inputs: &AddResolveInputs<'_, '_>,
    ) -> Result<Self, AddError> {
        Ok(Self { package_name, spec, trust_gate: add_trust_gate(inputs)? })
    }

    /// A request for the npm name of a JSR package. The install resolves a
    /// `jsr:` specifier without a trust check.
    pub(super) fn jsr(package_name: &'a str, spec: &'a str) -> Self {
        Self { package_name, spec, trust_gate: TrustGate::default() }
    }
}
/// Resolve an explicit `add <name>@<spec>` registry specifier to the
/// manifest range pnpm would record: the spec resolved to a concrete
/// version (through the *same* resolver path the follow-up install uses,
/// `resolutionMode`, `minimumReleaseAge` and `trustPolicy` included), carrying the operator
/// the existing entry pins, then the spec's, then the configured default. So
/// `pnpm add foo@^7` records `^7.8.4`, not `^7`.
///
/// The saved range can admit versions newer than the one picked (`foo@dev`
/// saved as `^3.9.4` while `3.9.10` exists), so the install has to be seeded
/// with [`PickedRange::version`] to lock it.
///
/// Returns `Ok(None)` (write the specifier verbatim) for anything that is
/// not a plain registry range/tag/version for `package_name` itself:
/// non-registry protocols (`git:`/`file:`/`workspace:`/URLs, which
/// [`parse_bare_specifier`] rejects), `npm:` aliases (resolving them risks
/// dropping the aliased target), and specifiers that resolve to no version.
pub(super) async fn resolve_explicit_registry_spec(
    request: RegistryRequest<'_>,
    previous: PreviousDeclaration<'_>,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<Option<PickedRange>, AddError> {
    let RegistryRequest { package_name, spec, trust_gate } = request;
    if spec.starts_with("npm:") {
        return Ok(None);
    }
    let add = inputs.add;
    let registry = package_registry(add.config, package_name);
    let Some(spec_parsed) = parse_explicit_registry_spec(package_name, spec, &registry) else {
        return Ok(None);
    };

    let picked = pick_add_version(
        AddPick {
            registry: &registry,
            spec: &spec_parsed,
            preferred_version_selectors: inputs.preferred_versions(manifest).get(package_name),
            latest_fallback: previous.latest_fallback,
            trust_gate: &trust_gate,
        },
        inputs,
    )
    .await?;
    let Some(picked) = picked else {
        return Ok(None);
    };

    let range = saved_registry_range(
        &picked.version,
        package_name,
        &registry,
        previous.specifier,
        spec,
        add.range_spec_style,
    );
    Ok(Some(PickedRange { range, version: picked.version.to_string() }))
}
/// A parsed registry specifier, and what steers the pick for it.
pub(super) struct AddPick<'a> {
    pub(super) registry: &'a str,
    pub(super) spec: &'a RegistryPackageSpec,
    pub(super) preferred_version_selectors: Option<&'a VersionSelectors>,
    pub(super) latest_fallback: LatestFallback,
    pub(super) trust_gate: &'a TrustGate,
}
/// Pick the version of `pick.spec` the follow-up install would resolve.
pub(super) async fn pick_add_version(
    pick: AddPick<'_>,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<Option<Arc<PackageVersion>>, AddError> {
    let AddResolveInputs { add, resolution, .. } = *inputs;
    let policy = add_pick_policy(inputs, &pick.spec.name)?;
    let ctx = pick_package_context(
        add.http_client,
        add.config,
        &policy,
        &resolution.meta_cache,
        &resolution.fetch_locker,
        resolution.store_view(add.config),
    );
    let opts = explicit_registry_pick_options(
        add.config,
        pick.registry,
        &policy,
        pick.preferred_version_selectors,
        pick.latest_fallback,
    );
    let trust_check = pick.trust_gate.pre_install_check(add.config, pick.registry);
    pick_trusted_package(&ctx, pick.spec, &opts, trust_check).await
        .map(|result| result.picked_package)
        .map_err(Box::new)
        .map_err(AddError::ResolveSpec)
}
/// What the manifest declares for the dependency an add rewrites.
#[derive(Default, Clone, Copy)]
pub(super) struct PreviousDeclaration<'a> {
    /// The specifier whose range operator the saved one keeps.
    pub(super) specifier: Option<&'a str>,
    /// Where `latest` moves for the version the project uses.
    pub(super) latest_fallback: LatestFallback,
}

/// Where `latest` moves for package `name`, which the manifest declares under
/// `alias` as `declared`. The locked version decides, and the declaration when
/// none is locked.
pub(super) fn project_latest_fallback(
    (alias, name): (&str, &str),
    declared: Option<&str>,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> LatestFallback {
    let Some(declared) = declared else {
        return LatestFallback::default();
    };
    let config = inputs.add.config;
    let manifest_dir = manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir");
    let locked = LockedVersions::of(inputs.add.lockfile.document, config, manifest_dir);
    if let (Ok(alias), Ok(name)) = (alias.parse::<PkgName>(), name.parse::<PkgName>())
        && let Some(version) = locked.version_in_use(&alias, &name)
    {
        return LatestFallback::for_version_in_use(version);
    }
    catalog_specifier(alias, declared, inputs)
        .and_then(|declared| {
            parse_bare_specifier(declared, Some(alias), "latest", &package_registry(config, name))
        })
        .filter(|declared| declared.name == name)
        .map(|declared| LatestFallback::for_declared_spec(&declared))
        .unwrap_or_default()
}
pub(super) fn add_pick_policy(
    inputs: &AddResolveInputs<'_, '_>,
    package_name: &str,
) -> Result<PickPolicy, AddError> {
    let add = inputs.add;
    let mut policy = PickPolicy::from_config_at(add.config, inputs.resolution.started_at)
        .map_err(AddError::MinimumReleaseAgeExclude)?;
    if needs_types_metadata(add, package_name) {
        // Bundled type declarations are absent from abbreviated and filtered metadata.
        policy.force_unfiltered_full_metadata();
    }
    Ok(policy)
}

pub(super) fn add_trust_gate(inputs: &AddResolveInputs<'_, '_>) -> Result<TrustGate, AddError> {
    TrustGate::of(inputs.add.config).map_err(AddError::TrustPolicyExclude)
}

fn needs_types_metadata(add: AddOptions<'_>, package_name: &str) -> bool {
    add.saves_types() && !add.config.offline && !package_name.starts_with("@types/")
}

/// Registry-host tarball URLs must remain verbatim even though the npm parser accepts them.
pub(super) fn parse_explicit_registry_spec(
    package_name: &str,
    spec: &str,
    registry: &str,
) -> Option<RegistryPackageSpec> {
    parse_bare_specifier(spec, Some(package_name), "latest", registry)
        .filter(|parsed| parsed.normalized_bare_specifier.is_none())
        .filter(|parsed| parsed.name == package_name)
}
/// The explicit range is authoritative; including the latest tag could exceed its bounds.
pub(super) fn explicit_registry_pick_options<'a>(
    config: &'a Config,
    registry: &'a str,
    policy: &'a PickPolicy,
    preferred_version_selectors: Option<&'a VersionSelectors>,
    latest_fallback: LatestFallback,
) -> PickPackageOptions<'a> {
    PickPackageOptions {
        registry,
        preferred_version_selectors,
        pick_lowest_version: policy.pick_lowest_direct,
        include_latest_tag: false,
        current_version: None,
        blocked_versions: None,
        policy: pnpm_resolving_npm_resolver::PackagePickPolicy {
            published_by: policy.published_by,
            fallback_published_by: None,
            published_by_exclude: policy.published_by_exclude.as_ref(),
            latest_fallback,
            trust_policy: Some(config.trust_policy),
        },
        request: pnpm_resolving_npm_resolver::MetadataPickRequest {
            dry_run: false,
            optional: false,
            refresh_metadata: false,
            metadata_max_age: None,
            update_checksums: false,
        },
    }
}
// Only registry specifiers contribute a saved range operator; path versions are incidental.
pub(super) fn saved_registry_range(
    version: &node_semver::Version,
    package_name: &str,
    registry: &str,
    prev_specifier: Option<&str>,
    spec: &str,
    range_spec_style: SaveRangeStyle,
) -> String {
    let prev_specifier =
        prev_specifier.filter(|prev| is_registry_style_specifier(prev, package_name, registry));
    let operator_source = range_spec_style.operator_source(prev_specifier, Some(spec));
    calc_version_range(version, operator_source.as_deref(), Some(spec), range_spec_style.style())
}
/// The registry `package_name` resolves against under the configured scopes.
pub(super) fn package_registry(config: &Config, package_name: &str) -> String {
    let registries: std::collections::HashMap<String, String> = config
        .resolved_registries()
        .into_iter()
        .collect();
    pick_registry_for_package(&registries, package_name, None)
}
/// Whether `specifier` is a plain registry range/tag/version for
/// `package_name` (not a non-registry protocol, path, or tarball URL), and
/// so carries a meaningful range operator.
pub(super) fn is_registry_style_specifier(
    specifier: &str,
    package_name: &str,
    registry: &str,
) -> bool {
    parse_bare_specifier(specifier, Some(package_name), "latest", registry)
        .is_some_and(|parsed| parsed.normalized_bare_specifier.is_none())
}
/// The dist-tag `package_selector` names, such as `legacy` in `foo@legacy`.
pub(super) fn requested_dist_tag(package_selector: &str) -> Option<&str> {
    is_aliased(package_selector)
        .then(|| version_specifier(package_selector))
        .flatten()
        .and_then(dist_tag)
}
/// The dist-tag `package_selector` requests, or `default_tag` when it names
/// no version.
pub(super) fn requested_dist_tag_or<'a>(
    package_selector: &'a str,
    default_tag: &'a str,
) -> Option<&'a str> {
    is_aliased(package_selector)
        .then(|| version_specifier(package_selector).unwrap_or(default_tag))
        .and_then(dist_tag)
}
fn is_aliased(package_selector: &str) -> bool {
    pnpm_resolving_parse_wanted_dependency::parse_wanted_dependency(package_selector)
        .alias
        .is_some()
}
fn version_specifier(package_selector: &str) -> Option<&str> {
    super::specifier::split_name_spec(package_selector).1.filter(|specifier| !specifier.is_empty())
}
fn dist_tag(specifier: &str) -> Option<&str> {
    (!specifier.contains(':') && node_semver::Range::parse(specifier).is_err()).then_some(specifier)
}
