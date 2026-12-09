//! The resolver of `crate:` dependencies.

use crate::{
    BIN_DIR,
    CrateToolBuilder,
    ResolvedCrateTool,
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
    calc_version_range,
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
    let requirement = if query.compatible { request.requirement } else { "" };
    let builder = builder().map_err(|error| Box::new(error) as ResolveError)?;
    let latest =
        builder.latest_version(request.name, requirement).await.map_err(into_resolve_error)?;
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
    let tool = if opts.refresh.update == UpdateBehavior::Latest {
        resolve_latest_tool(&*builder, request).await?
    } else {
        builder.resolve(request.name, request.requirement).await.map_err(into_resolve_error)?
    };
    Ok(Some(resolved(wanted_dependency, opts, request, &tool.version, tool.resolution)))
}

async fn resolve_latest_tool(
    builder: &dyn CrateToolBuilder,
    request: CrateToolRequest<'_>,
) -> Result<ResolvedCrateTool, ResolveError> {
    let latest = builder.resolve(request.name, "").await.map_err(into_resolve_error)?;
    if !request.requirement.is_empty()
        && requirement_may_exceed_stable(request.requirement)
        && let Ok(declared) = builder.resolve(request.name, request.requirement).await
        && is_higher_version(&declared.version, &latest.version)
    {
        return Ok(declared);
    }
    Ok(latest)
}

fn requirement_may_exceed_stable(requirement: &str) -> bool {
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

fn is_higher_version(candidate: &str, baseline: &str) -> bool {
    let (Ok(candidate), Ok(baseline)) =
        (semver::Version::parse(candidate), semver::Version::parse(baseline))
    else {
        return false;
    };
    candidate > baseline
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
            Some(calc_crate_specifier(wanted_dependency, opts, request, version))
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
    opts: &ResolveOptions,
    request: CrateToolRequest<'_>,
    version: &str,
) -> String {
    let range = match version.parse::<node_semver::Version>() {
        Ok(parsed) => calc_version_range(
            &parsed,
            wanted_dependency.prev_specifier.as_deref(),
            None,
            opts.specifier.range_spec_style.unwrap_or_default(),
        ),
        Err(_) => version.to_string(),
    };
    format!("{CRATE_PROTOCOL}{}@{range}", request.name)
}

fn into_resolve_error(report: miette::Report) -> ResolveError {
    let diagnostic: Box<dyn Diagnostic + Send + Sync> = report.into();
    diagnostic
}

#[cfg(test)]
mod tests;
