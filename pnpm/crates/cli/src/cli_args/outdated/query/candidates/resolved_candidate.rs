use super::{
    super::{
        OutdatedQuery,
        TargetVersion,
    },
    OutdatedCandidate,
    dereference_catalog,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_lockfile_preferred_versions::get_version_selector_type;
use pnpm_package_manifest::PackageManifest;
use pnpm_resolving_npm_resolver::parse_jsr_specifier_to_registry_package_spec;
use pnpm_tool_protocol::CrateToolRequest;

/// A candidate the query checks, with its catalog entry followed.
pub(super) struct ResolvedCandidate<'a> {
    pub(super) candidate: OutdatedCandidate<'a>,
    pub(super) bare_specifier: String,
    /// The [`Declaration::package_name`](super::Declaration::package_name)
    /// of the candidate.
    pub(super) package_name: String,
}

/// The `candidates` the query checks, each resolved once for both the
/// declaration count and the update lookup.
pub(super) fn resolve_checked_candidates<'a>(
    candidates: Vec<OutdatedCandidate<'a>>,
    query: &OutdatedQuery<'_>,
    catalogs: &Catalogs,
) -> miette::Result<Vec<ResolvedCandidate<'a>>> {
    candidates
        .into_iter()
        .filter(|candidate| is_checked(query, candidate))
        .map(|candidate| {
            let (bare_specifier, package_name) = resolve_candidate(catalogs, &candidate)?;
            Ok(ResolvedCandidate { candidate, bare_specifier, package_name })
        })
        .collect()
}

/// Whether the query checks `candidate` for an update at all.
fn is_checked(query: &OutdatedQuery<'_>, candidate: &OutdatedCandidate<'_>) -> bool {
    // The `--tag` rewrite only rewrites a plain version, range, or tag
    // declaration. Every other one (an engine, a catalog entry, an `npm:`
    // alias, a named-registry or `jsr:` spec) is not offered an update that
    // cannot apply. Querying `<alias>@<tag>` on the default registry would
    // also read the wrong packument for most of them.
    !(matches!(query.target_version, TargetVersion::Tag(_))
        && (candidate.is_engine || get_version_selector_type(candidate.bare_specifier).is_none()))
}

/// The specifier `candidate` resolves through, with a catalog entry
/// followed, and the registry package name that specifier names.
fn resolve_candidate(
    catalogs: &Catalogs,
    candidate: &OutdatedCandidate<'_>,
) -> miette::Result<(String, String)> {
    let bare_specifier = dereference_catalog(catalogs, candidate.alias, candidate.bare_specifier)?;
    let package_name = if candidate.is_engine {
        candidate.alias.to_string()
    } else {
        registry_package_name(candidate.alias, &bare_specifier)
    };
    Ok((bare_specifier.into_owned(), package_name))
}

/// The name the registry serves `bare_specifier` under, whatever alias
/// the manifest declares it with.
pub(super) fn registry_package_name(alias: &str, bare_specifier: &str) -> String {
    if let Some(request) = CrateToolRequest::parse(bare_specifier) {
        return request.name.to_string();
    }
    // A malformed `jsr:` specifier keeps its alias: resolving it reports
    // the error.
    if let Ok(Some(jsr)) =
        parse_jsr_specifier_to_registry_package_spec(bare_specifier, Some(alias), "latest")
    {
        return jsr.spec.name;
    }
    PackageManifest::resolve_registry_dependency(alias, bare_specifier).0.to_string()
}

#[cfg(test)]
mod tests;
