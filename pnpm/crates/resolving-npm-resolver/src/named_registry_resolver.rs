//! Named-registry resolver.
//!
//! Parses a `<alias>:` specifier through
//! [`parse_named_registry_specifier_to_registry_package_spec`], looks
//! the alias up in the merged named-registries map, and picks the
//! version against that registry's URL. The result carries
//! `resolved_via = "named-registry"` and the scoped package name as
//! the alias, so an edge that declares no name of its own is installed
//! under its original name. An edge declared under a manifest key keeps
//! that key.
//!
//! Authentication piggybacks on the existing per-URL `.npmrc`
//! mechanism: a `//npm.pkg.github.com/:_authToken=...` entry takes
//! effect for `gh:` specifiers (and analogously for any user-configured
//! alias) because the resolver looks the auth header up by the
//! resolved registry URL, not the alias name.

use std::collections::{
    HashMap,
    HashSet,
};

use pnpm_lockfile::{
    DeclaredRegistryPrefixes,
    registry_server_type,
};

use pnpm_resolving_resolver_base::{
    LatestInfo,
    LatestQuery,
    ResolveError,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    Resolver,
    UpdateBehavior,
    WantedDependency,
};

use crate::{
    npm_resolver::{
        PickFromRegistryOptions,
        RegistryPick,
        no_matching_version,
        pick_from_registry_with_guard,
        swallowed_as_no_latest,
        validate_revision_selector,
    },
    parse_bare_specifier::{
        NamedRegistryPackageSpec,
        parse_named_registry_specifier_to_registry_package_spec,
    },
    pick_package::{
        OfflineStoreView,
        PackageMetaCache,
    },
    pick_package_from_meta::RegistryPackageSpec,
    violation_codes::MINIMUM_RELEASE_AGE_VIOLATION_CODE,
};

/// Provenance tag emitted on [`ResolveResult::resolved_via`] when the
/// picker drove a `<alias>:` specifier through a configured named
/// registry.
const NAMED_REGISTRY_RESOLVED_VIA: &str = "named-registry";

/// Named-registry resolver.
///
/// One instance per install. Same plumbing as [`crate::NpmResolver`],
/// with the already-merged-and-validated map of named registries and a
/// precomputed set of alias names the parser checks against.
///
/// Construct the maps with
/// [`crate::merge_named_registries`] so user-defined URLs are
/// validated up front and the built-in `gh:` alias is always
/// present.
pub struct NamedRegistryResolver<Cache: PackageMetaCache> {
    /// Merged map of `<alias> → <registry URL>`. Built-in entries
    /// (`gh:` → GitHub Packages) plus any user-supplied overrides
    /// from `pnpm-workspace.yaml#namedRegistries`. Already validated;
    /// every URL parses and is HTTP or HTTPS.
    pub registries_by_prefix: HashMap<String, String>,
    /// Precomputed key set of [`Self::registries_by_prefix`]. The parser
    /// checks aliases against this set per call, so caching it
    /// avoids rebuilding the set for every resolve.
    pub registry_names: HashSet<String>,
    /// The scope routes plain ranges resolve through, `default` included.
    /// The key prefix of a resolved package depends on where a plain range
    /// of its name routes (see
    /// [`DeclaredRegistryPrefixes::alias_key_prefix`]).
    pub registries: HashMap<String, String>,
    /// The prefixes the project declares, which decide the prefix a
    /// resolved id carries.
    pub declared_prefixes: DeclaredRegistryPrefixes,
    pub metadata: crate::RegistryMetadataClient<Cache>,
    pub format: crate::RegistryMetadataFormat,
    pub cache_policy: crate::MetadataCachePolicy,
    pub store_view: Option<OfflineStoreView>,
}

impl<Cache: PackageMetaCache + 'static> Resolver for NamedRegistryResolver<Cache> {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        Box::pin(self.resolve_impl(wanted_dependency, opts))
    }

    fn resolve_latest<'a>(
        &'a self,
        query: &'a LatestQuery,
        opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(self.resolve_latest_impl(query, opts))
    }
}

impl<Cache: PackageMetaCache + 'static> NamedRegistryResolver<Cache> {
    async fn resolve_impl(
        &self,
        wanted_dependency: &WantedDependency,
        opts: &ResolveOptions,
    ) -> Result<Option<ResolveResult>, ResolveError> {
        let Some(bare_specifier) = wanted_dependency.bare_specifier.as_deref() else {
            return Ok(None);
        };
        let Some(NamedRegistryPackageSpec { spec, registry_name }) =
            self.parse_specifier(wanted_dependency, opts, bare_specifier)?
        else {
            return Ok(None);
        };
        validate_revision_selector(&spec)?;

        // Defensive: should never trigger because the parser checks
        // the alias set first, but kept as a belt-and-braces guard.
        let Some(registry) = self.registries_by_prefix.get(&registry_name) else {
            return Ok(None);
        };

        let optional = wanted_dependency.optional.unwrap_or(false);
        let picked = match self.pick_from_registry(registry, &spec, opts, optional).await? {
            RegistryPick::Picked(picked) => picked,
            RegistryPick::NoMatchingVersion(meta) => {
                return Err(no_matching_version(wanted_dependency, registry, &meta));
            }
        };

        crate::npm_resolver::RegistryResolutionSource {
            resolved_via: NAMED_REGISTRY_RESOLVED_VIA,
            registry,
            registry_name: self.key_prefix(&registry_name, registry, &spec.name),
            server_type: registry_server_type(&self.format.registry_options_by_url, registry),
        }
        .build_result(
            &picked,
            &opts.policy,
            &self.metadata.picked_manifest_cache,
            crate::npm_resolver::ResolvedSpecifier::prefixed(
                wanted_dependency,
                opts,
                &spec,
                &format!("{registry_name}:"),
                &spec.name,
                &picked.version,
            ),
        )
        .map(Some)
    }

    /// See [`DeclaredRegistryPrefixes::alias_key_prefix`].
    fn key_prefix<'a>(&'a self, alias: &'a str, registry: &str, name: &str) -> Option<&'a str> {
        let routed_registry = pnpm_lockfile::registry_for_package(&self.registries, name, None);
        self.declared_prefixes.alias_key_prefix(alias, registry, routed_registry)
    }

    fn parse_specifier(
        &self,
        wanted_dependency: &WantedDependency,
        opts: &ResolveOptions,
        bare_specifier: &str,
    ) -> Result<Option<NamedRegistryPackageSpec>, ResolveError> {
        let default_tag = opts.version.default_tag.as_deref().unwrap_or("latest");

        let parsed = parse_named_registry_specifier_to_registry_package_spec(
            bare_specifier,
            &self.registry_names,
            wanted_dependency.alias.as_deref(),
            default_tag,
        )
        .map_err(|err| Box::new(err) as ResolveError)?;
        Ok(parsed)
    }

    async fn resolve_latest_impl(
        &self,
        query: &LatestQuery,
        opts: &ResolveOptions,
    ) -> Result<Option<LatestInfo>, ResolveError> {
        let mut wanted = query.wanted_dependency.clone();
        if wanted.bare_specifier.is_none() {
            wanted.bare_specifier = Some("latest".to_string());
        }
        let mut resolve_opts = opts.clone();
        if !query.compatible {
            resolve_opts.refresh.update = UpdateBehavior::Latest;
            resolve_opts.version.latest_current_version.clone_from(&query.current_version);
        }
        let result = match self.resolve_impl(&wanted, &resolve_opts).await {
            Ok(result) => result,
            Err(err) if swallowed_as_no_latest(&err, opts) => {
                return Ok(Some(LatestInfo { latest_manifest: None, published_at: None }));
            }
            Err(err) => return Err(err),
        };
        let Some(result) = result else {
            return Ok(None);
        };
        if result.policy_violation
            .as_ref()
            .is_some_and(|violation| violation.code == MINIMUM_RELEASE_AGE_VIOLATION_CODE)
        {
            return Ok(Some(LatestInfo { latest_manifest: None, published_at: None }));
        }
        Ok(Some(LatestInfo {
            latest_manifest: result.package.manifest,
            published_at: result.package.published_at,
        }))
    }

    async fn pick_from_registry(
        &self,
        registry: &str,
        spec: &RegistryPackageSpec,
        opts: &ResolveOptions,
        optional: bool,
    ) -> Result<RegistryPick, ResolveError> {
        let selectors = crate::preferred_overlay::preferred_selectors(opts, &spec.name);
        let base_selectors = selectors.as_deref();
        let ctx =
            self.metadata.pick_context(&self.format, self.cache_policy, self.store_view.as_ref());
        let pick_opts =
            PickFromRegistryOptions::new(registry, spec, opts, base_selectors, optional, None);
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
}

#[cfg(test)]
mod tests;
