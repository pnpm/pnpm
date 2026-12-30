pub(super) use namespace::{
    ecosystem_package_keys,
    namespace_collision_error,
    validate_artifact_owner_name,
    validate_namespace,
    validate_registry_key,
    validate_registry_name,
};

mod namespace;
mod rules;

use super::{
    HostedConfig,
    TarballFormat,
    UpstreamConfig,
    config_file::{
        DefaultRegistryFile,
        HostedFile,
        RegistryFile,
        UpstreamFile,
    },
    upstream::{
        UpstreamConfigFile,
        resolve_upstream_config,
    },
};
use indexmap::IndexMap;
use pnpm_env_replace::EnvVar;
use pnpr_error::RegistryError;
use pnpr_registry::{
    Ecosystem,
    PackagePattern,
    Registries,
    Registry,
    RegistryConfigError,
};
use rules::claimed;
use std::collections::BTreeSet;

/// Turn a static [`RegistryConfigError`] into the server-wide config error so a
/// bad registry set fails startup and config reload like any other.
pub(super) fn registry_err(err: &RegistryConfigError) -> RegistryError {
    RegistryError::InvalidConfig { reason: err.to_string() }
}

/// Build the validated [`Registries`] graph (and the hosted table) from the
/// resolved upstreams and the `registries:` block. Every upstream is an upstream
/// registry; `registries:` adds hosted, further upstream, and router registries.
/// Upstream registries declared under `registries:` are folded into `upstreams` so they
/// reuse the same serving and route-classification machinery. Fails closed on
/// any name collision, malformed registry, or invalid routing graph.
///
/// With `resolve_upstreams` false (the registry surface is disabled), an
/// upstream registry still joins the graph for validation but its credentials
/// and serving config are not resolved, a resolver-only tier must not fail
/// on (or carry) upstream secrets it never uses.
pub(super) fn build_registries<Sys: EnvVar>(
    upstreams: &mut IndexMap<String, UpstreamConfig>,
    registry_files: IndexMap<String, RegistryFile>,
    default_registry: Option<DefaultRegistryFile>,
    resolve_upstreams: bool,
) -> Result<ResolvedRegistryGraph, RegistryError> {
    let (default_registry, defaults) = resolve_default_registry(default_registry)?;
    let mut builder = RegistryGraphBuilder::default();
    // Every configured upstream is, by definition, an upstream registry addressable
    // at `/~<name>/`. No declared patterns ⇒ it serves every name.
    for name in upstreams.keys() {
        validate_registry_name(name)?;
        builder.graph.insert(name.clone(), Registry::Upstream { patterns: Vec::new() });
    }
    for (name, file) in registry_files {
        builder.add::<Sys>(name, file, upstreams, resolve_upstreams)?;
    }
    let registries = builder.ecosystems
        .iter()
        .filter(|(_, ecosystem)| **ecosystem != Ecosystem::Npm)
        .fold(Registries::new(builder.graph, default_registry), |registries, (name, ecosystem)| {
            registries.with_ecosystem(name.to_owned(), *ecosystem)
        });
    let registries = registries.with_defaults(defaults);
    registries.validate().map_err(|err| registry_err(&err))?;
    check_hosted_tar_sources(&registries, &builder.hosted, &builder.tar_registries)?;
    Ok(ResolvedRegistryGraph {
        hosted: builder.hosted,
        registries,
        tar_registries: builder.tar_registries,
    })
}

/// The shared default registry or the per-ecosystem target names.
pub(super) fn resolve_default_registry(
    default_registry: Option<DefaultRegistryFile>,
) -> Result<(Option<String>, IndexMap<Ecosystem, String>), RegistryError> {
    match default_registry {
        Some(DefaultRegistryFile::Shared(name)) => Ok((Some(name), IndexMap::new())),
        Some(DefaultRegistryFile::Ecosystems(defaults)) => {
            let defaults = defaults
                .into_iter()
                .map(|(ecosystem, name)| {
                    validate_registry_name(&name)?;
                    Ok((ecosystem, name))
                })
                .collect::<Result<IndexMap<_, _>, RegistryError>>()?;
            Ok((None, defaults))
        }
        None => Ok((None, IndexMap::new())),
    }
}

/// The registry graph under construction: the hosted registries' configs,
/// every registry's routing entry and the ecosystem each serves.
#[derive(Default)]
pub(super) struct RegistryGraphBuilder {
    pub(super) hosted: IndexMap<String, HostedConfig>,
    pub(super) graph: IndexMap<String, Registry>,
    pub(super) ecosystems: IndexMap<String, Ecosystem>,
    pub(super) tar_registries: BTreeSet<String>,
}

impl RegistryGraphBuilder {
    pub(super) fn add<Sys: EnvVar>(
        &mut self,
        name: String,
        file: RegistryFile,
        upstreams: &mut IndexMap<String, UpstreamConfig>,
        resolve_upstreams: bool,
    ) -> Result<(), RegistryError> {
        validate_registry_name(&name)?;
        if self.graph.contains_key(&name) {
            return Err(RegistryError::InvalidConfig {
                reason: format!(
                    "registry {name:?} collides with another registry or upstream of the same name",
                ),
            });
        }
        if declares_tar_tarballs(&name, &file)? {
            self.tar_registries.insert(name.clone());
        }
        match file {
            RegistryFile::Hosted(registry) => {
                let (config, ecosystem, patterns) =
                    build_hosted_entry(&name, registry, &self.hosted, &self.ecosystems)?;
                self.hosted.insert(name.clone(), config);
                self.ecosystems.insert(name.clone(), ecosystem);
                self.graph.insert(name, Registry::Hosted { patterns });
            }
            RegistryFile::Upstream(upstream) => {
                let (resolved, ecosystem, patterns) =
                    build_upstream_entry::<Sys>(&name, *upstream, resolve_upstreams)?;
                self.ecosystems.insert(name.clone(), ecosystem);
                if let Some(resolved) = resolved {
                    upstreams.insert(name.clone(), resolved);
                }
                self.graph.insert(name, Registry::Upstream { patterns });
            }
            RegistryFile::Router(router) => {
                self.graph.insert(name, Registry::Router { sources: router.sources });
            }
        }
        Ok(())
    }
}

/// A hosted registry that declares `tarballs: tar` stores its versions as
/// tars, with no `.tgz`, so a router that serves `.tgz` files cannot list it.
fn check_hosted_tar_sources(
    registries: &Registries,
    hosted: &IndexMap<String, HostedConfig>,
    tar_registries: &BTreeSet<String>,
) -> Result<(), RegistryError> {
    let tgz_routers = registries
        .names()
        .filter(|name| registries.is_router(name))
        .filter(|name| !tar_registries.contains(*name));
    for router in tgz_routers {
        let tar_source = registries
            .sources(router, Ecosystem::Npm)
            .into_iter()
            .filter(|source| hosted.contains_key(*source))
            .find(|source| tar_registries.contains(*source));
        if let Some(source) = tar_source {
            return Err(RegistryError::InvalidConfig {
                reason: format!(
                    "router {router:?} serves `.tgz` files but lists {source:?}, which declares `tarballs: tar` and stores no `.tgz`; declare `tarballs: tar` on {router:?} or remove {source:?} from its sources",
                ),
            });
        }
    }
    Ok(())
}

/// Whether `file` declares `tarballs: tar`, which only an npm registry may.
fn declares_tar_tarballs(name: &str, file: &RegistryFile) -> Result<bool, RegistryError> {
    let (tarballs, ecosystem) = match file {
        RegistryFile::Hosted(hosted) => (hosted.tarballs, hosted.ecosystem),
        RegistryFile::Upstream(upstream) => (upstream.tarballs, upstream.ecosystem),
        RegistryFile::Router(router) => (router.tarballs, None),
    };
    if tarballs != Some(TarballFormat::Tar) {
        return Ok(false);
    }
    if ecosystem.is_some_and(|ecosystem| ecosystem != Ecosystem::Npm) {
        return Err(RegistryError::InvalidConfig {
            reason: format!(
                "registry {name:?} declares `tarballs`, which only an npm registry serves",
            ),
        });
    }
    Ok(true)
}

/// The serving config, ecosystem and claimed patterns of one `hosted:` registry.
pub(super) fn build_hosted_entry(
    name: &str,
    registry: HostedFile,
    hosted: &IndexMap<String, HostedConfig>,
    ecosystems: &IndexMap<String, Ecosystem>,
) -> Result<(HostedConfig, Ecosystem, Vec<PackagePattern>), RegistryError> {
    let namespace = registry.namespace.unwrap_or_default();
    validate_namespace(name, &namespace)?;
    let ecosystem = registry.ecosystem.unwrap_or_default();
    if !ecosystem.hostable() {
        return Err(RegistryError::InvalidConfig {
            reason: format!(
                "registry {name:?} serves `{ecosystem}`, which only an upstream serves",
            ),
        });
    }
    if let Some((other, _)) = hosted
        .iter()
        .find(|(other_name, existing): &(&String, &HostedConfig)| {
            existing.namespace == namespace
                && ecosystems
                    .get(*other_name)
                    .copied()
                    .unwrap_or_default()
                    == ecosystem
        })
    {
        return Err(namespace_collision_error(name, &namespace, other));
    }
    let patterns: Vec<_> =
        ecosystem_package_keys(name, ecosystem, &registry.packages)?.into_values().collect();
    let rules = claimed(patterns.clone());
    Ok((HostedConfig { namespace, rules }, ecosystem, patterns))
}

/// An environment in which every variable is set to a stand-in, for checking
/// an upstream's settings without reading its credential.
struct UnreadCredentials;

impl EnvVar for UnreadCredentials {
    fn var(_name: &str) -> Option<String> {
        Some("unread".to_string())
    }
}

/// The resolved serving config, ecosystem and claimed patterns of one
/// `upstream:` registry. A resolver-only tier gets no serving config back,
/// but its settings are checked all the same, with each credential left
/// unread.
pub(super) fn build_upstream_entry<Sys: EnvVar>(
    name: &str,
    upstream: UpstreamFile,
    resolve_upstreams: bool,
) -> Result<(Option<UpstreamConfig>, Ecosystem, Vec<PackagePattern>), RegistryError> {
    let ecosystem = upstream.ecosystem.unwrap_or_default();
    let patterns: Vec<_> =
        ecosystem_package_keys(name, ecosystem, &upstream.packages)?.into_values().collect();
    let rules = claimed(patterns.clone());
    if !resolve_upstreams {
        resolve_upstream_registry::<UnreadCredentials>(name, upstream)?;
        return Ok((None, ecosystem, patterns));
    }
    let mut resolved = resolve_upstream_registry::<Sys>(name, upstream)?;
    resolved.rules = rules;
    Ok((Some(resolved), ecosystem, patterns))
}

/// Resolve an `upstream:` registry into the shared [`UpstreamConfig`] runtime
/// shape. A `public` upstream is anonymous: declaring `auth` or `headers` on
/// one is rejected, because a public origin sends no credential.
pub(super) fn resolve_upstream_registry<Sys: EnvVar>(
    name: &str,
    file: UpstreamFile,
) -> Result<UpstreamConfig, RegistryError> {
    validate_upstream_access(name, &file)?;
    validate_npm_only_settings(name, &file)?;
    let checksums = upstream_checksums(name, &file)?;
    let upstream_config_file = UpstreamConfigFile {
        url: file.url,
        auth: file.auth,
        headers: file.headers,
        packument_ttl: file.packument_ttl,
        timeout: file.timeout,
        max_packument_size: file.max_packument_size,
        max_fails: file.max_fails,
        fail_timeout: file.fail_timeout,
        cache: file.cache,
        trust_tarballs_after: file.trust_tarballs_after,
        search: file.search,
        public: file.public,
        minimum_release_age: file.minimum_release_age,
        minimum_release_age_exclude: file.minimum_release_age_exclude,
    };
    let mut resolved = resolve_upstream_config::<Sys>(name, upstream_config_file)?;
    resolved.caching.checksums = checksums;
    Ok(resolved)
}

fn validate_npm_only_settings(name: &str, file: &UpstreamFile) -> Result<(), RegistryError> {
    if file.ecosystem.unwrap_or_default() == Ecosystem::Npm {
        return Ok(());
    }
    let setting = if file.minimum_release_age.is_some()
        || !file.minimum_release_age_exclude.is_empty()
    {
        "minimumReleaseAge"
    } else if file.trust_tarballs_after.is_some() {
        "trustTarballsAfter"
    } else {
        return Ok(());
    };
    Err(RegistryError::InvalidConfig {
        reason: format!(
            "upstream registry {name:?} declares {setting}, which only npm registries support",
        ),
    })
}

/// The checksum source of a `files` upstream: a `checksums` manifest name or
/// `api: github`, which no other ecosystem reads.
fn upstream_checksums(
    name: &str,
    file: &UpstreamFile,
) -> Result<Option<crate::FileChecksums>, RegistryError> {
    let field = match (&file.checksums, file.api) {
        (None, None) => return Ok(None),
        (Some(_), Some(_)) => "`checksums` and `api`, which exclude each other",
        (Some(_), None) => "`checksums`",
        (None, Some(_)) => "`api`",
    };
    let invalid = |reason: &str| RegistryError::InvalidConfig {
        reason: format!("upstream registry {name:?} declares {field}, {reason}"),
    };
    if file.ecosystem != Some(Ecosystem::Files) {
        return Err(invalid("which only a `files` registry reads"));
    }
    match &file.checksums {
        _ if file.api.is_some() && file.checksums.is_some() => Err(invalid("so declare one")),
        Some(manifest) if !crate::is_plain_file_name(manifest) => {
            Err(invalid("which must be a file name"))
        }
        Some(manifest) => Ok(Some(crate::FileChecksums::Manifest(manifest.clone()))),
        None => Ok(Some(crate::FileChecksums::GitHub)),
    }
}

/// Public origins must reject credentials and access gates rather than silently
/// exposing private data or sending credentials to anonymous origins.
pub(super) fn validate_upstream_access(
    name: &str,
    file: &UpstreamFile,
) -> Result<(), RegistryError> {
    if file.public && file.auth.is_some() {
        return Err(RegistryError::InvalidConfig {
            reason: format!(
                "upstream registry {name:?} is `public` but also declares `auth`; a public origin \
                 sends no credential",
            ),
        });
    }
    if file.public && !file.headers.is_empty() {
        // A public origin is fetched anonymously, so it sends no request headers
        // at all. Rejecting *any* custom header (not just `Authorization`) closes
        // the door on a credential smuggled through `X-Api-Key`, a cookie, or any
        // other header on a registry that is meant to be reachable anonymously.
        return Err(RegistryError::InvalidConfig {
            reason: format!(
                "upstream registry {name:?} is `public` but declares custom `headers`; a public \
                 origin is fetched anonymously and sends none",
            ),
        });
    }
    Ok(())
}

/// What [`build_registries`] builds from the `registries:` block.
pub(super) struct ResolvedRegistryGraph {
    pub(super) hosted: IndexMap<String, HostedConfig>,
    pub(super) registries: Registries,
    pub(super) tar_registries: BTreeSet<String>,
}

pub(super) struct ResolvedFileRegistries {
    pub(super) upstreams: IndexMap<String, UpstreamConfig>,
    pub(super) hosted: IndexMap<String, HostedConfig>,
    pub(super) registries: Registries,
    pub(super) tar_registries: BTreeSet<String>,
}

pub(super) fn resolve_file_registries<Sys: EnvVar>(
    registries: IndexMap<String, RegistryFile>,
    default_registry: Option<DefaultRegistryFile>,
    registry_enabled: bool,
) -> Result<ResolvedFileRegistries, RegistryError> {
    let mut upstreams: IndexMap<String, UpstreamConfig> = IndexMap::new();
    let ResolvedRegistryGraph { hosted, registries, tar_registries } =
        build_registries::<Sys>(&mut upstreams, registries, default_registry, registry_enabled)?;
    Ok(ResolvedFileRegistries { upstreams, hosted, registries, tar_registries })
}
