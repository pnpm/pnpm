pub(crate) use versions::current_versions_from_importer;

use super::{
    Declaration,
    ImporterOutdated,
    OutdatedMetadata,
    OutdatedPackage,
    OutdatedQuery,
    OutdatedRun,
    TargetLinks,
    TargetVersion,
    TrustChange,
};
use crate::cli_args::engine_deps::{
    DeclaredEngineDep,
    min_version_of_spec,
};
use node_semver::Version;
use pnpm_catalogs_protocol_parser::parse_catalog_protocol as dereference_catalog_protocol;
use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency as CatalogWantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_lockfile_preferred_versions::get_version_selector_type;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_resolving_npm_resolver::{
    TrustEvidence,
    get_manifest_trust_evidence,
};
use pnpm_resolving_resolver_base::{
    LatestQuery,
    PreferredVersions,
    VersionSelectorEntry,
    VersionSelectorType,
    VersionSelectors,
    WantedDependency as ResolverWantedDependency,
};
use pnpm_time::parse_packument_timestamp;
use pnpm_tool_protocol::{
    CrateToolRequest,
    RegistryToolRequest,
};
use resolved_candidate::{
    ResolvedCandidate,
    resolve_checked_candidates,
};
use std::{
    borrow::Cow,
    collections::HashMap,
    sync::Arc,
};
use versions::ComparableVersion;

pub(super) struct OutdatedCandidate<'a> {
    pub(super) alias: &'a str,
    pub(super) group: DependencyGroup,
    pub(super) bare_specifier: &'a str,
    current: ComparableVersion,
    pub(super) is_engine: bool,
}

pub(super) fn collect_importer_candidates<'a>(
    manifest: &'a PackageManifest,
    current_versions: &HashMap<String, Option<ComparableVersion>>,
    engine_deps: &'a [DeclaredEngineDep],
    query: &OutdatedQuery<'_>,
    catalogs: &Catalogs,
) -> miette::Result<Vec<OutdatedCandidate<'a>>> {
    let mut candidates = Vec::new();
    for &group in query.include_direct {
        for (alias, bare_specifier) in manifest.dependencies([group]) {
            if let Some(candidate) = direct_outdated_candidate(
                alias,
                group,
                bare_specifier,
                current_versions,
                query,
                catalogs,
            )? {
                candidates.push(candidate);
            }
        }
    }
    let mut seen_engines = std::collections::HashSet::new();
    for dep in engine_deps {
        if let Some(candidate) = engine_outdated_candidate(dep, query, &mut seen_engines) {
            candidates.push(candidate);
        }
    }
    Ok(candidates)
}

fn engine_outdated_candidate<'a>(
    dep: &'a DeclaredEngineDep,
    query: &OutdatedQuery<'_>,
    seen: &mut std::collections::HashSet<(&'a str, &'static str, &'a str)>,
) -> Option<OutdatedCandidate<'a>> {
    let key = (dep.name.as_str(), dep.group.into(), dep.raw_specifier.as_str());
    (query.matches_name(&dep.name) && seen.insert(key)).then_some(OutdatedCandidate {
        alias: &dep.name,
        group: dep.group,
        bare_specifier: &dep.resolver_bare_specifier,
        current: dep.current.clone()?.into(),
        is_engine: true,
    })
}

fn direct_outdated_candidate<'a>(
    alias: &'a str,
    group: DependencyGroup,
    bare_specifier: &'a str,
    current_versions: &HashMap<String, Option<ComparableVersion>>,
    query: &OutdatedQuery<'_>,
    catalogs: &Catalogs,
) -> miette::Result<Option<OutdatedCandidate<'a>>> {
    if !query.matches_name(alias) {
        return Ok(None);
    }
    let current = match current_versions.get(alias) {
        Some(Some(version)) => Some(version.clone()),
        // A resolution that names no registry version, such as a git or
        // `file:` one, has nothing to compare against.
        Some(None) if !pnpm_tool_protocol::is_tool_specifier(bare_specifier) => None,
        _ => current_version_from_specifier(catalogs, alias, bare_specifier)?.map(Into::into),
    };
    Ok(current.map(|current| OutdatedCandidate {
        alias,
        group,
        bare_specifier,
        current,
        is_engine: false,
    }))
}

fn current_version_from_specifier(
    catalogs: &Catalogs,
    alias: &str,
    bare_specifier: &str,
) -> miette::Result<Option<Version>> {
    let resolved_specifier = dereference_catalog(catalogs, alias, bare_specifier)?;
    if resolved_specifier.starts_with("workspace:") {
        return Ok(None);
    }
    if let Some(request) = CrateToolRequest::parse(&resolved_specifier) {
        return Ok(super::crate_requirement::minimum_of_crate_requirement(request.requirement));
    }
    let (package_name, specifier) =
        PackageManifest::resolve_registry_dependency(alias, &resolved_specifier);
    Ok(min_version_of_spec(package_name, specifier))
}

async fn outdated_dependency(
    run: &OutdatedRun,
    query: &OutdatedQuery<'_>,
    workspace: &str,
    resolved: ResolvedCandidate<'_>,
) -> miette::Result<Option<OutdatedPackage>> {
    let latest = resolve_outdated_target(
        run,
        query,
        &resolved.candidate,
        resolved.bare_specifier.clone(),
        &resolved.package_name,
    )
    .await?;
    let Some((target_manifest, published_at)) =
        latest.and_then(|latest| Some((latest.latest_manifest?, latest.published_at)))
    else {
        return Ok(None);
    };
    let Some(mut package) = outdated_target(query, workspace, &resolved, &target_manifest) else {
        return Ok(None);
    };
    package.metadata.published_at = published_at.as_deref().and_then(parse_packument_timestamp);
    // A Cargo index records no trust evidence, so asking it again finds none.
    let has_trust_evidence = !resolved.candidate.is_engine
        && CrateToolRequest::parse(&resolved.bare_specifier).is_none();
    if query.apply_trust_policy && has_trust_evidence {
        package.metadata.trust = Some(TrustChange {
            current: current_trust_evidence(run, &package, resolved.bare_specifier).await,
            target: get_manifest_trust_evidence(&target_manifest),
        });
    }
    Ok(Some(package))
}

/// The outdated dependencies among the `candidates` the query checks, and
/// the package names those candidates declare.
pub(super) async fn importer_outdated(
    run: &OutdatedRun,
    query: &OutdatedQuery<'_>,
    workspace: &str,
    candidates: Vec<OutdatedCandidate<'_>>,
) -> miette::Result<ImporterOutdated> {
    let candidates = resolve_checked_candidates(candidates, query, &run.catalogs)?;
    let declared_package_names = candidates
        .iter()
        .map(|candidate| candidate.package_name.clone())
        .collect();
    let mut candidates = candidates.into_iter();
    let mut outdated = Vec::new();
    while candidates.len() > 0 {
        let fetches = candidates
            .by_ref()
            .take(run.config.network_concurrency.max(1))
            .map(|candidate| outdated_dependency(run, query, workspace, candidate));
        for result in futures_util::future::join_all(fetches).await {
            outdated.extend(result?);
        }
    }
    Ok(ImporterOutdated { outdated, declared_package_names })
}

/// The trust evidence of the version `package` has installed, or `None`
/// when it cannot be read.
///
/// `bare_specifier` is resolved again with the installed version
/// preferred, so the lookup goes to the registry the specifier names and
/// reads the packument the target resolution already fetched. The release
/// age and trust filters are dropped: they decide what to install, and the
/// installed version is already chosen. A pick other than the installed
/// version, such as a dist-tag's, is discarded.
async fn current_trust_evidence(
    run: &OutdatedRun,
    package: &OutdatedPackage,
    bare_specifier: String,
) -> Option<TrustEvidence> {
    let mut options = run.resolve_options.clone();
    options.policy = pnpm_resolving_resolver_base::ResolutionPolicyOptions::default();
    options.version.preferred_versions = Arc::new(PreferredVersions::from([(
        package.package_name.clone(),
        VersionSelectors::from([(
            package.current.to_string(),
            VersionSelectorEntry::Plain(VersionSelectorType::Version),
        )]),
    )]));
    let manifest = run.resolver
        .resolve_latest(
            &LatestQuery {
                wanted_dependency: ResolverWantedDependency {
                    alias: Some(package.alias.clone()),
                    bare_specifier: Some(bare_specifier),
                    optional: Some(package.belongs_to == DependencyGroup::Optional),
                    ..ResolverWantedDependency::default()
                },
                compatible: true,
                current_version: None,
            },
            &options,
        )
        .await
        .ok()??
        .latest_manifest?;
    let picked = manifest
        .get("version")
        .and_then(serde_json::Value::as_str)?
        .parse::<Version>()
        .ok()?;
    (picked == package.current).then(|| get_manifest_trust_evidence(&manifest)).flatten()
}

#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "Only catalog specifiers reach the conversion, and owning `alias` would allocate for every non-catalog dependency."
    )
)]
fn dereference_catalog<'a>(
    catalogs: &Catalogs,
    alias: &str,
    bare_specifier: &'a str,
) -> miette::Result<Cow<'a, str>> {
    if dereference_catalog_protocol(bare_specifier).is_none() {
        return Ok(Cow::Borrowed(bare_specifier));
    }
    let wanted = CatalogWantedDependency {
        alias: alias.to_string(),
        bare_specifier: bare_specifier.to_string(),
    };
    match resolve_from_catalog(catalogs, &wanted, CatalogAnchor::AsWritten) {
        CatalogResolutionResult::Found(found) => Ok(Cow::Owned(found.resolution.specifier)),
        CatalogResolutionResult::Misconfiguration(misconfiguration) => {
            Err(miette::Report::new(misconfiguration.error))
        }
        CatalogResolutionResult::Unused => Ok(Cow::Borrowed(bare_specifier)),
    }
}

async fn resolve_outdated_target(
    run: &OutdatedRun,
    query: &OutdatedQuery<'_>,
    candidate: &OutdatedCandidate<'_>,
    bare_specifier: String,
    resolved_package_name: &str,
) -> miette::Result<Option<pnpm_resolving_resolver_base::LatestInfo>> {
    // A tag target resolves the tag itself, whatever the declared range
    // admits. A package that publishes no such tag drops out of the list the
    // way one with no compatible target does.
    let (bare_specifier, compatible) = match query.target_version {
        TargetVersion::Tag(tag) => (tag.to_string(), true),
        TargetVersion::Latest => (bare_specifier, false),
        TargetVersion::WithinRange => (bare_specifier, true),
    };
    let mut options = run.resolve_options.clone();
    options.version.version_in_use = Some(candidate.current.version.clone());
    let result = run.resolver.resolve_latest(
        &LatestQuery {
            wanted_dependency: ResolverWantedDependency {
                alias: Some(candidate.alias.to_string()),
                bare_specifier: Some(bare_specifier),
                optional: Some(candidate.group == DependencyGroup::Optional),
                ..ResolverWantedDependency::default()
            },
            compatible,
            current_version: query.follow_prerelease_channels.then(|| {
                candidate.current.version.clone()
            }),
        },
        &options,
    )
    .await;
    match result {
        Ok(latest) => Ok(latest),
        Err(error) if tag_query_misses(query, &error) => Ok(None),
        Err(error) => Err({
            let reason = pnpm_network::redact_url_credentials(&error.to_string());
            miette::miette!(
                code = "ERR_PNPM_OUTDATED_REGISTRY_ERROR",
                r#"Failed to fetch metadata for "{resolved_package_name}": {reason}"#,
            )
        }),
    }
}

/// Whether a failed tag-target query means the package has no such tag
/// rather than a registry problem: the resolver found the packument but no
/// version the tag names.
fn tag_query_misses(
    query: &OutdatedQuery<'_>,
    error: &pnpm_resolving_resolver_base::ResolveError,
) -> bool {
    matches!(query.target_version, TargetVersion::Tag(_))
        && error.is::<pnpm_resolving_resolver_base::NoMatchingVersionError>()
}

/// Whether moving to `target` changes the dependency. A tag target may be
/// older than the current version, and a declaration tracking another tag is
/// rewritten to the requested one even when both name the same version.
fn target_moves(
    target_version: TargetVersion<'_>,
    target: &Version,
    current: &Version,
    declared: &str,
) -> bool {
    match target_version {
        TargetVersion::Tag(tag) => {
            target != current
                || (matches!(get_version_selector_type(declared), Some(VersionSelectorType::Tag))
                    && declared != tag)
        }
        TargetVersion::Latest | TargetVersion::WithinRange => target > current,
    }
}

#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "The workspace name is copied only for a target that moves, and the caller shares one borrowed name across every candidate."
    )
)]
fn outdated_target(
    query: &OutdatedQuery<'_>,
    workspace: &str,
    resolved: &ResolvedCandidate<'_>,
    target_manifest: &pnpm_resolving_resolver_base::SharedDependencyManifest,
) -> Option<OutdatedPackage> {
    let candidate = &resolved.candidate;
    let published = target_manifest.get("version")?.as_str()?;
    let target = parse_target_version(&resolved.bare_specifier, published)?;
    let deprecated = target_manifest
        .get("deprecated")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    if !(target_moves(
        query.target_version,
        &target.version,
        &candidate.current.version,
        candidate.bare_specifier,
    ) || (query.include_deprecated && deprecated.is_some()))
    {
        return None;
    }
    let declaration = Declaration {
        specifier: candidate.bare_specifier.to_string(),
        package_name: resolved.package_name.clone(),
    };
    Some(OutdatedPackage {
        alias: candidate.alias.to_string(),
        package_name: target_package_name(candidate, target_manifest, &resolved.package_name),
        belongs_to: candidate.group,
        wanted: candidate.current.version.clone(),
        current: candidate.current.version.clone(),
        github_action: false,
        metadata: OutdatedMetadata {
            display_versions: candidate.current.display_versions(&target),
            deprecated,
            workspace: Some(workspace.to_string()),
            declaration: Some(declaration),
            links: target_links(target_manifest),
            ..OutdatedMetadata::default()
        },
        target: target.version,
    })
}

fn parse_target_version(bare_specifier: &str, published: &str) -> Option<ComparableVersion> {
    if RegistryToolRequest::parse(bare_specifier).is_some() {
        ComparableVersion::tool(published)
    } else {
        published
            .parse::<Version>()
            .ok()
            .map(ComparableVersion::from)
    }
}

fn target_links(
    target_manifest: &pnpm_resolving_resolver_base::SharedDependencyManifest,
) -> TargetLinks {
    TargetLinks {
        homepage: target_manifest
            .get("homepage")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        repository: target_manifest
            .get("repository")
            .and_then(repository_url)
            .map(str::to_string),
    }
}

fn repository_url(repository: &serde_json::Value) -> Option<&str> {
    repository
        .as_str()
        .or_else(|| repository.get("url").and_then(serde_json::Value::as_str))
}

fn target_package_name(
    candidate: &OutdatedCandidate<'_>,
    target_manifest: &pnpm_resolving_resolver_base::SharedDependencyManifest,
    resolved_package_name: &str,
) -> String {
    if candidate.is_engine {
        return candidate.alias.to_string();
    }
    target_manifest
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(resolved_package_name)
        .to_string()
}

mod resolved_candidate;
#[cfg(test)]
mod tests;
mod versions;
