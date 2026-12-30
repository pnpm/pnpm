//! The config-derived version-pick policy shared by the install resolver
//! chain and command-level registry lookups, so they pick byte-identical
//! versions (`minimumReleaseAge` and `resolutionMode` included).

use jiff::Timestamp;
#[cfg(feature = "runtime-provisioning")]
use pnpm_config::Tool;
use pnpm_config::{
    Config,
    NeedsFullMetadataFor,
    ResolutionMode,
    TrustPolicy,
    version_policy::{
        PackageVersionPolicy,
        VersionPolicyError,
        create_package_version_policy,
    },
};
#[cfg(feature = "runtime-provisioning")]
use pnpm_engine_pm_yarn_resolver::YarnResolver;
#[cfg(feature = "runtime-provisioning")]
use pnpm_engine_runtime_bun_resolver::BunResolver;
#[cfg(feature = "runtime-provisioning")]
use pnpm_engine_runtime_deno_resolver::DenoResolver;
#[cfg(feature = "runtime-provisioning")]
use pnpm_engine_runtime_node_resolver::NodeResolver;
#[cfg(feature = "runtime-provisioning")]
use pnpm_engine_runtime_rustup_resolver::RustupResolver;
use pnpm_network::ThrottledClient;
use pnpm_resolving_default_resolver::DefaultResolver;
use pnpm_resolving_npm_resolver::{
    InMemoryPackageMetaCache,
    MergeNamedRegistriesError,
    NamedRegistryResolver,
    NpmResolver,
    OfflineStoreView,
    PackumentFetchLocker,
    PickPackageContext,
    TrustCheckOptions,
    merge_named_registries,
    shared_packument_fetch_locker,
    shared_picked_manifest_cache,
};
use pnpm_resolving_resolver_base::{
    Resolver,
    allow_missing_release_time,
};
use pnpm_time::ReleaseCutoff;
use std::sync::Arc;

/// The version-pick knobs derived purely from [`Config`]. Computed once per
/// command so every lookup in that run shares the same cutoff and metadata
/// policy.
#[expect(clippy::struct_excessive_bools, reason = "the version-pick switches derived from config")]
pub struct PickPolicy {
    /// `resolutionMode: time-based`.
    pub time_based: bool,
    /// `resolutionMode` picks the lowest satisfying direct version.
    pub pick_lowest_direct: bool,
    /// Force full packument metadata when time-based resolution needs
    /// publication dates and the registry does not declare
    /// `supportsTimeField`, or when `NoDowngrade` trust-policy checks
    /// require trust evidence from a non-pnpr registry.
    pub full_metadata: bool,
    /// The same question asked of one registry, so a registry that declares
    /// `supportsTimeField` is not charged for full metadata because another
    /// one needs it.
    pub needs_full_metadata_for: NeedsFullMetadataFor,
    /// Read and write pnpm's filtered full-metadata mirror when a full
    /// packument is fetched. The filtered mirror keeps only the fields an
    /// install reads, so a caller that needs any other field has to clear
    /// this (see [`Self::force_unfiltered_full_metadata`]).
    pub filter_metadata: bool,
    /// `minimumReleaseAge` cutoff: only versions published at or before
    /// this instant are eligible. `None` disables the maturity filter.
    pub published_by: Option<Timestamp>,
    /// `minimumReleaseAgeExclude` policy, exempting matching packages from
    /// the cutoff.
    pub published_by_exclude: Option<PackageVersionPolicy>,
}

impl PickPolicy {
    /// Derive the policy from config, with the `minimumReleaseAge` cutoff
    /// counted back from [`Config::resolved_reference_time`]. Errors only when
    /// `minimumReleaseAgeExclude` contains an invalid rule.
    ///
    /// The cutoff is computed once per call. Share the
    /// returned policy across an operation so every lookup uses the same
    /// cutoff instant.
    pub fn from_config(config: &Config) -> Result<Self, VersionPolicyError> {
        Self::from_config_at(config, config.resolved_reference_time())
    }

    /// [`Self::from_config`] with extra `minimumReleaseAgeExclude` specs
    /// merged on top of the config value before the exclude policy is
    /// compiled. `pnpm audit --fix update` uses this to let the resolver
    /// install patched versions that the maturity cutoff would otherwise
    /// block. With no extra specs this is exactly [`Self::from_config`].
    pub fn from_config_with_extra_excludes(
        config: &Config,
        extra_excludes: Option<&[String]>,
    ) -> Result<Self, VersionPolicyError> {
        let mut policy = Self::from_config(config)?;
        let Some(extra) = extra_excludes.filter(|extra| !extra.is_empty()) else {
            return Ok(policy);
        };
        let mut merged = config.minimum_release_age_exclude.clone().unwrap_or_default();
        merged.extend(extra.iter().cloned());
        policy.published_by_exclude = Some(create_package_version_policy(&merged)?);
        Ok(policy)
    }

    /// Read the full packument verbatim from every registry, whatever the
    /// config's own metadata policy asks for. Keeps the fields install
    /// metadata drops, `homepage` among them.
    pub fn force_unfiltered_full_metadata(&mut self) {
        // All three or none: the per-registry answer outranks
        // `full_metadata` wherever a registry is in hand, and a filtered
        // fetch keeps only the fields an install reads.
        self.full_metadata = true;
        self.needs_full_metadata_for = Arc::new(|_registry, _requirements| true);
        self.filter_metadata = false;
    }

    /// [`Self::from_config`] with an explicit `now`, so callers that derive
    /// the policy more than once within an operation can anchor every
    /// `minimumReleaseAge` cutoff to the same instant.
    pub(crate) fn from_config_at(
        config: &Config,
        now: Timestamp,
    ) -> Result<Self, VersionPolicyError> {
        let time_based = config.resolution_mode == ResolutionMode::TimeBased;
        let pick_lowest_direct = config.resolution_mode.picks_lowest_direct();
        let full_metadata = config.requires_full_metadata_for_resolution();
        let published_by =
            config.minimum_release_age_cutoff(now).map(ReleaseCutoff::saturating_timestamp);
        let published_by_exclude = config.minimum_release_age_exclude
            .as_deref()
            .filter(|patterns| !patterns.is_empty())
            .map(create_package_version_policy)
            .transpose()?;
        Ok(PickPolicy {
            time_based,
            pick_lowest_direct,
            full_metadata,
            needs_full_metadata_for: config.requires_full_metadata_for_registry_fn(),
            filter_metadata: config.requires_filtered_full_metadata(),
            published_by,
            published_by_exclude,
        })
    }
}

/// The `trustPolicy: no-downgrade` gate every pick of a new version passes.
/// Full metadata is forced on under the policy, so a pick holds the
/// per-version `time` and trust evidence the check reads. The default
/// enforces no policy.
#[derive(Default)]
pub(crate) struct TrustGate {
    /// `None` when the policy is `off`.
    pub(crate) policy: Option<TrustPolicy>,
    pub(crate) exclude: Option<PackageVersionPolicy>,
}

impl TrustGate {
    /// Errors only when `trustPolicyExclude` contains an invalid rule.
    pub(crate) fn of(config: &Config) -> Result<Self, VersionPolicyError> {
        Ok(Self {
            policy: match config.trust_policy {
                TrustPolicy::Off => None,
                TrustPolicy::NoDowngrade => Some(TrustPolicy::NoDowngrade),
            },
            exclude: config.trust_policy_exclude
                .as_deref()
                .filter(|patterns| !patterns.is_empty())
                .map(create_package_version_policy)
                .transpose()?,
        })
    }

    /// The check a pick from `registry` ahead of an install runs. It drops
    /// the warning about an undated version, which the install repeats.
    pub(crate) fn pre_install_check(
        &self,
        config: &Config,
        registry: &str,
    ) -> Option<TrustCheckOptions<'_>> {
        (self.policy == Some(TrustPolicy::NoDowngrade)).then(|| TrustCheckOptions {
            trust_policy_exclude: self.exclude.as_ref(),
            trust_policy_ignore_after_minutes: config.trust_policy_ignore_after,
            now: config.reference_time,
            ignore_missing_time_field: allow_missing_release_time(
                Some(&config.registry_options_by_url),
                registry,
                config.minimum_release_age_ignore_missing_time,
            ),
            warn: None,
        })
    }
}

/// The resolvers of npm packages alone, from the default and the named
/// registries. It leaves runtimes and tools unclaimed.
///
/// # Errors
///
/// See [`create_configured_registry_resolver`].
pub fn create_configured_package_resolver(
    config: &Config,
    http_client: Arc<ThrottledClient>,
    policy: &PickPolicy,
) -> Result<DefaultResolver, MergeNamedRegistriesError> {
    let npm = create_configured_npm_resolver(config, http_client, policy);
    let named = create_configured_named_registry_resolver(config, &npm, policy)?;
    Ok(DefaultResolver::new(vec![Box::new(npm), Box::new(named)]))
}

/// Constructs the registry resolver chain used by config-driven, command-level version
/// lookups with the same registry, authentication, cache, network, and metadata
/// settings as an install. The supplied [`PickPolicy`] keeps version selection
/// aligned with the install operation that derived it.
///
/// # Errors
///
/// Returns an error when the configured named-registry prefixes cannot be
/// merged into an unambiguous resolver map.
#[cfg_attr(
    not(feature = "runtime-provisioning"),
    expect(clippy::needless_pass_by_value, reason = "the runtime resolvers consume `http_client`")
)]
pub fn create_configured_registry_resolver(
    config: &Config,
    http_client: Arc<ThrottledClient>,
    policy: &PickPolicy,
) -> Result<DefaultResolver, MergeNamedRegistriesError> {
    let registry_resolver: Arc<dyn Resolver> =
        Arc::new(create_configured_package_resolver(config, Arc::clone(&http_client), policy)?);
    let mut chain: Vec<Box<dyn Resolver>> = vec![Box::new(Arc::clone(&registry_resolver))];
    #[cfg(feature = "runtime-provisioning")]
    {
        let platforms = runtime_platforms(config);
        chain.push(Box::new(create_configured_node_resolver(config, Arc::clone(&http_client))));
        chain.push(Box::new(
            DenoResolver::new(Arc::clone(&http_client), Arc::clone(&registry_resolver))
                .with_platforms(platforms.clone()),
        ));
        chain.push(Box::new(
            BunResolver::new(Arc::clone(&http_client), Arc::clone(&registry_resolver))
                .with_mirror(config.tool_mirror(Tool::Bun))
                .with_platforms(platforms.clone())
                .with_cache_dir(config.cache_dir.clone())
                .with_retry_opts(config.retry_opts()),
        ));
        chain.push(Box::new(
            RustupResolver::new(Arc::clone(&http_client))
                .with_mirror(config.tool_mirror(Tool::Rust))
                .with_platforms(platforms),
        ));
        let auth = pnpm_engine_pm_yarn_resolver::GitHubAuth::from_strict_ssl(config.tls.strict_ssl);
        chain.push(Box::new(YarnResolver::new(Arc::clone(&http_client), auth)));
        chain.push(Box::new(create_configured_tool_registry_resolver(config, http_client)));
        chain.push(Box::new(pnpm_crate_tool::CrateToolResolver));
    }
    #[cfg(not(feature = "runtime-provisioning"))]
    chain.push(Box::new(pnpm_resolving_default_resolver::UnavailableToolResolver));
    Ok(DefaultResolver::new(chain))
}

#[cfg(feature = "runtime-provisioning")]
pub(crate) fn create_configured_tool_registry_resolver(
    config: &Config,
    http_client: Arc<ThrottledClient>,
) -> pnpm_tool_registry_resolver::ToolRegistryResolver {
    let (resolve, required) = config.tool_platforms();
    let auth = pnpm_tool_registry_resolver::GitHubAuth::from_strict_ssl(config.tls.strict_ssl);
    let mirror = config
        .tool_mirror(Tool::GitHub)
        .map(|base| {
            pnpm_tool_registry_resolver::GithubMirror::new(
                base.to_owned(),
                (*config.auth_headers).clone(),
            )
        });
    pnpm_tool_registry_resolver::ToolRegistryResolver::new(http_client, auth)
        .with_github_mirror(mirror)
        .with_platforms(resolve, required)
        .with_release_tools(config.gh_release_tools.clone().unwrap_or_default())
        .with_missing_release_time(
            pnpm_tool_registry_resolver::MissingReleaseTime::from_ignore_missing_time(
                config.minimum_release_age_ignore_missing_time,
            ),
        )
}

fn create_configured_named_registry_resolver(
    config: &Config,
    npm: &NpmResolver<InMemoryPackageMetaCache>,
    policy: &PickPolicy,
) -> Result<NamedRegistryResolver<InMemoryPackageMetaCache>, MergeNamedRegistriesError> {
    let registries_by_prefix = merge_named_registries(
        &config.registries_by_prefix
            .clone()
            .into_iter()
            .collect(),
    )?;
    Ok(NamedRegistryResolver {
        registry_names: registries_by_prefix
            .keys()
            .cloned()
            .collect(),
        registries_by_prefix,
        registries: npm.registries.clone(),
        declared_prefixes: npm.declared_prefixes.clone(),
        metadata: pnpm_resolving_npm_resolver::RegistryMetadataClient {
            http_client: Arc::clone(&npm.metadata.http_client),
            auth_headers: Arc::clone(&npm.metadata.auth_headers),
            meta_cache: Arc::clone(&npm.metadata.meta_cache),
            fetch_locker: Arc::clone(&npm.metadata.fetch_locker),
            picked_manifest_cache: Arc::clone(&npm.metadata.picked_manifest_cache),
            cache_dir: npm.metadata.cache_dir.clone(),
            retry_opts: npm.metadata.retry_opts,
        },
        format: pnpm_resolving_npm_resolver::RegistryMetadataFormat {
            full_metadata: policy.full_metadata,
            needs_full_metadata_for: Some(Arc::clone(&policy.needs_full_metadata_for)),
            filter_metadata: policy.filter_metadata,
            registry_options_by_url: Arc::clone(&npm.format.registry_options_by_url),
            minimum_release_age: npm.format.minimum_release_age,
        },
        cache_policy: npm.cache_policy,
        store_view: offline_store_view(config),
    })
}

#[cfg(feature = "runtime-provisioning")]
pub(crate) fn create_configured_node_resolver(
    config: &Config,
    http_client: Arc<ThrottledClient>,
) -> NodeResolver {
    let mut node_resolver =
        NodeResolver::new_with_auth(http_client, Arc::clone(&config.auth_headers));
    node_resolver.mirrors = pnpm_engine_runtime_node_resolver::NodeMirrors {
        mirror: config.tool_mirror(Tool::Node).map(ToString::to_string),
        channel_mirrors: config.tool_channel_mirrors(Tool::Node),
        node_download_mirrors: config.node_download_mirrors.clone(),
    };
    node_resolver.offline = config.offline;
    node_resolver.ignore_missing_time = config.minimum_release_age_ignore_missing_time;
    node_resolver.cache_dir = Some(config.cache_dir.clone());
    node_resolver.platforms = runtime_platforms(config);
    node_resolver.retry_opts = config.retry_opts();
    node_resolver
}

/// The runtime downloads a resolution without a lockfile records.
#[cfg(feature = "runtime-provisioning")]
fn runtime_platforms(config: &Config) -> pnpm_resolving_resolver_base::VariantPlatforms {
    pnpm_resolving_resolver_base::VariantPlatforms {
        resolve: config.tool_platforms().0,
        refresh: false,
        offline: config.offline,
    }
}

fn create_configured_npm_resolver(
    config: &Config,
    http_client: Arc<ThrottledClient>,
    policy: &PickPolicy,
) -> NpmResolver<InMemoryPackageMetaCache> {
    NpmResolver {
        registries: config
            .resolved_registries()
            .into_iter()
            .collect(),
        declared_prefixes: config.declared_registry_prefixes(),
        metadata: pnpm_resolving_npm_resolver::RegistryMetadataClient {
            http_client,
            auth_headers: Arc::clone(&config.auth_headers),
            meta_cache: Arc::<InMemoryPackageMetaCache>::default(),
            fetch_locker: shared_packument_fetch_locker(),
            picked_manifest_cache: shared_picked_manifest_cache(),
            cache_dir: Some(config.cache_dir.clone()),
            retry_opts: config.retry_opts(),
        },
        format: pnpm_resolving_npm_resolver::RegistryMetadataFormat {
            full_metadata: policy.full_metadata,
            needs_full_metadata_for: Some(Arc::clone(&policy.needs_full_metadata_for)),
            filter_metadata: policy.filter_metadata,
            registry_options_by_url: Arc::new(config.registry_options_by_url.clone()),
            minimum_release_age: config.release_age_window_from_now(),
        },
        cache_policy: pnpm_resolving_npm_resolver::MetadataCachePolicy {
            network: config.network_policy(),
            ignore_missing_time_field: config.minimum_release_age_ignore_missing_time,
        },
        store_view: offline_store_view(config),
    }
}

/// The store view an offline pick consults to prefer versions whose tarball
/// the store already holds. `None` online, and when the store has no index.
pub(crate) fn offline_store_view(config: &Config) -> Option<OfflineStoreView> {
    OfflineStoreView::open_for_offline(config.offline, &config.store_dir, config.frozen_store)
}

/// Build the [`PickPackageContext`] shared by every config-driven pick in a
/// `pnpm add`/`update` pre-resolution, so every pre-resolution derives
/// byte-identical context.
///
/// `meta_cache`, `fetch_locker` and `store_view` are borrowed from
/// caller-owned locals: each pre-resolution runs its own short-lived cache
/// rather than sharing the install's, and opens the store view (see
/// [`offline_store_view`]) once for all of its picks.
pub(crate) fn pick_package_context<'a>(
    http_client: &'a ThrottledClient,
    config: &'a Config,
    policy: &'a PickPolicy,
    meta_cache: &'a InMemoryPackageMetaCache,
    fetch_locker: &'a PackumentFetchLocker,
    store_view: Option<&'a OfflineStoreView>,
) -> PickPackageContext<'a, InMemoryPackageMetaCache> {
    PickPackageContext {
        pnpr_format: Some(pnpm_resolving_npm_resolver::PnprFormatPolicy {
            registry_options: &config.registry_options_by_url,
            minimum_release_age: config.release_age_window_from_now(),
        }),
        full_metadata: policy.full_metadata,
        needs_full_metadata_for: Some(policy.needs_full_metadata_for.as_ref()),
        filter_metadata: policy.filter_metadata,
        cache_policy: pnpm_resolving_npm_resolver::MetadataCachePolicy {
            network: config.network_policy(),
            ignore_missing_time_field: config.minimum_release_age_ignore_missing_time,
        },
        store_view,
        metadata: pnpm_resolving_npm_resolver::MetadataRequestContext {
            meta_cache,
            fetch_locker,
            cache_dir: Some(&config.cache_dir),
            http: pnpm_resolving_npm_resolver::MetadataHttpClient {
                http_client,
                auth_headers: &config.auth_headers,
                retry_opts: config.retry_opts(),
            },
        },
    }
}

#[cfg(all(test, not(feature = "runtime-provisioning")))]
mod tests;

#[cfg(test)]
mod reference_time_tests;
