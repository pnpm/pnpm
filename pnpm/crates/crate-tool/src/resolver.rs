//! The resolver of `crate:` dependencies.

use crate::{
    BIN_DIR,
    CrateToolBuilder,
    builder,
};
use miette::Diagnostic;
use pnpm_lockfile::{
    CrateResolution,
    LockfileResolution,
};
use pnpm_resolving_resolver_base::{
    LatestInfo,
    LatestQuery,
    ResolutionRefreshOptions,
    ResolveError,
    ResolveFuture,
    ResolveLatestFuture,
    ResolveOptions,
    ResolveResult,
    ResolvedPackageInfo,
    Resolver,
    UpdateBehavior,
    WantedDependency,
};
use pnpm_tool_protocol::{
    CRATE_PROTOCOL,
    CrateToolRequest,
};
use std::sync::Arc;

/// The `resolvedVia` of a crate.
const RESOLVED_VIA: &str = "cargo-index";

/// Resolves `crate:` dependencies through the registered
/// [`CrateToolBuilder`].
#[derive(Debug, Default, Clone, Copy)]
pub struct CrateToolResolver;

impl Resolver for CrateToolResolver {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        Box::pin(resolve(wanted_dependency, opts))
    }

    fn resolve_latest<'a>(
        &'a self,
        query: &'a LatestQuery,
        _opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(resolve_latest(query))
    }
}

async fn resolve_latest(query: &LatestQuery) -> Result<Option<LatestInfo>, ResolveError> {
    let Some(request) =
        query.wanted_dependency.bare_specifier.as_deref().and_then(CrateToolRequest::parse)
    else {
        return Ok(None);
    };
    let builder = builder().map_err(|error| Box::new(error) as ResolveError)?;
    let latest = if query.compatible {
        builder
            .latest_versions(request.name, &[request.requirement])
            .await
            .map_err(into_resolve_error)?
            .pop()
            .flatten()
    } else {
        newest_release(&*builder, request).await?
    };
    Ok(Some(LatestInfo {
        latest_manifest: latest.map(|version| {
            Arc::new(serde_json::json!({
                "name": request.name,
                "version": version,
            }))
        }),
    }))
}

async fn resolve(
    wanted_dependency: &WantedDependency,
    opts: &ResolveOptions,
) -> Result<Option<ResolveResult>, ResolveError> {
    let Some(request) =
        wanted_dependency.bare_specifier.as_deref().and_then(CrateToolRequest::parse)
    else {
        return Ok(None);
    };
    if let Some((version, resolution)) = kept_crate(&opts.refresh) {
        return Ok(Some(resolved(wanted_dependency, opts, request, version, resolution.clone())));
    }
    let builder = builder().map_err(|error| Box::new(error) as ResolveError)?;
    let newest = if opts.refresh.update == UpdateBehavior::Latest {
        newest_release(&*builder, request).await?
            .map(|newest| not_below_locked(newest, &opts.refresh))
    } else {
        None
    };
    // A complete version names that release alone, so only the picked
    // release is downloaded and checked.
    let requirement = newest.as_deref().unwrap_or(request.requirement);
    let tool = builder.resolve(request.name, requirement).await.map_err(into_resolve_error)?;
    Ok(Some(resolved(wanted_dependency, opts, request, &tool.version, tool.resolution)))
}

/// The release an update to the latest moves `request` to: the newest stable
/// release, or the newest one the declared requirement accepts when that is
/// a higher prerelease. Read from the Cargo index alone.
async fn newest_release(
    builder: &dyn CrateToolBuilder,
    request: CrateToolRequest<'_>,
) -> Result<Option<String>, ResolveError> {
    let requirements: &[&str] =
        if accepts_prereleases(request.requirement) { &["", request.requirement] } else { &[""] };
    let versions =
        builder.latest_versions(request.name, requirements).await.map_err(into_resolve_error)?;
    Ok(versions
        .into_iter()
        .flatten()
        .filter_map(|version| semver::Version::parse(&version).ok())
        .max()
        .map(|version| version.to_string()))
}

/// `newest`, or the locked release when that is newer. `minimumReleaseAge`
/// can hold back every release from the locked one on, and an update does
/// not roll a tool back for that.
fn not_below_locked(newest: String, refresh: &ResolutionRefreshOptions) -> String {
    let locked = refresh.current_pkg.as_ref().and_then(|current| current.version.as_deref());
    match (locked.map(semver::Version::parse), semver::Version::parse(&newest)) {
        (Some(Ok(locked)), Ok(picked)) if locked > picked => locked.to_string(),
        _ => newest,
    }
}

fn accepts_prereleases(requirement: &str) -> bool {
    if let Ok(version) = semver::Version::parse(requirement) {
        return !version.pre.is_empty();
    }
    semver::VersionReq::parse(requirement)
        .is_ok_and(|req| {
            req.comparators
                .iter()
                .any(|comp| !comp.pre.is_empty())
        })
}

/// The locked release of the crate, which the resolver returns as it is
/// unless an update runs or the walk reopened this edge.
fn kept_crate(refresh: &ResolutionRefreshOptions) -> Option<(&str, &CrateResolution)> {
    if refresh.update != UpdateBehavior::Off
        || refresh.update_checksums
        || refresh.repick_current_version
    {
        return None;
    }
    let current = refresh.current_pkg.as_ref()?;
    let LockfileResolution::Crate(resolution) = &current.resolution else { return None };
    Some((current.version.as_deref()?, resolution))
}

fn resolved(
    wanted_dependency: &WantedDependency,
    opts: &ResolveOptions,
    request: CrateToolRequest<'_>,
    version: &str,
    resolution: CrateResolution,
) -> ResolveResult {
    // The executables are known once the crate is built, and the build
    // names them in its own manifest. This one says only that there are
    // some, which is what the lockfile records.
    let manifest = serde_json::json!({
        "name": request.name,
        "version": version,
        "directories": { "bin": BIN_DIR },
    });
    let normalized_bare_specifier =
        if opts.specifier.calc_specifier && opts.refresh.update == UpdateBehavior::Latest {
            Some(calc_crate_specifier(wanted_dependency, request, version))
        } else {
            wanted_dependency.bare_specifier.clone()
        };
    ResolveResult {
        id: format!("{}@{CRATE_PROTOCOL}{version}", request.name).into(),
        resolution: LockfileResolution::Crate(resolution),
        resolved_via: RESOLVED_VIA.to_string(),
        normalized_bare_specifier,
        alias: wanted_dependency.alias.clone(),
        policy_violation: None,
        package: ResolvedPackageInfo { manifest: Some(Arc::new(manifest)), ..Default::default() },
    }
}

fn calc_crate_specifier(
    wanted_dependency: &WantedDependency,
    request: CrateToolRequest<'_>,
    version: &str,
) -> String {
    let previous = wanted_dependency.prev_specifier
        .as_deref()
        .and_then(CrateToolRequest::parse)
        .map(|previous| previous.requirement);
    // An entry without a requirement already follows the newest stable
    // release, so it stays without one.
    if previous == Some("") {
        return format!("{CRATE_PROTOCOL}{}", request.name);
    }
    let requirement = match semver::Version::parse(version) {
        Ok(version) => crate_requirement(&version, previous),
        Err(_) => version.to_string(),
    };
    format!("{CRATE_PROTOCOL}{}@{requirement}", request.name)
}

/// The Cargo requirement that pins `version` with the operator of
/// `previous`, as an update of a `Cargo.toml` requirement keeps it.
///
/// Unlike in `Cargo.toml`, a complete bare version is an exact pin, as it is
/// for `cargo install`. A bare partial version (`1.2`) is a caret
/// requirement. Any other requirement (`>=1.0, <1.6`) is kept while it
/// accepts `version`, and becomes a caret requirement otherwise.
fn crate_requirement(version: &semver::Version, previous: Option<&str>) -> String {
    let Some(previous) = previous.map(str::trim) else { return format!("^{version}") };
    if semver::Version::parse(previous).is_ok() {
        return version.to_string();
    }
    let Ok(req) = semver::VersionReq::parse(previous) else { return format!("^{version}") };
    let prefix = match req.comparators.as_slice() {
        [comparator] if comparator.op == semver::Op::Caret => "^",
        [comparator] if comparator.op == semver::Op::Tilde => "~",
        [comparator] if comparator.op == semver::Op::Exact => "=",
        _ if req.matches(version) => return previous.to_string(),
        _ => "^",
    };
    format!("{prefix}{version}")
}

fn into_resolve_error(report: miette::Report) -> ResolveError {
    let diagnostic: Box<dyn Diagnostic + Send + Sync> = report.into();
    diagnostic
}

#[cfg(test)]
mod tests;
