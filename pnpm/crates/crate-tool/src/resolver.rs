//! The resolver of `crate:` dependencies.

use crate::{
    builder,
    executable_path,
};
use miette::Diagnostic;
use pnpm_lockfile::{
    CrateResolution,
    LockfileResolution,
};
use pnpm_resolving_resolver_base::{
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
/// [`CrateToolBuilder`](crate::CrateToolBuilder).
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
        _query: &'a LatestQuery,
        _opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        Box::pin(async { Ok(None) })
    }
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
        return Ok(Some(resolved(wanted_dependency, request, version, resolution.clone())));
    }
    let builder = builder().map_err(|error| Box::new(error) as ResolveError)?;
    let tool =
        builder.resolve(request.name, request.requirement).await.map_err(into_resolve_error)?;
    Ok(Some(resolved(wanted_dependency, request, &tool.version, tool.resolution)))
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
    let version = current.version.as_deref()?;
    let version = version
        .rsplit('@')
        .next()
        .unwrap_or(version);
    Some((version, resolution))
}

fn resolved(
    wanted_dependency: &WantedDependency,
    request: CrateToolRequest<'_>,
    version: &str,
    resolution: CrateResolution,
) -> ResolveResult {
    let bin: serde_json::Map<String, serde_json::Value> = resolution.bin
        .iter()
        .map(|name| (name.clone(), executable_path(name).into()))
        .collect();
    let manifest = serde_json::json!({
        "name": request.name,
        "version": version,
        "bin": bin,
    });
    ResolveResult {
        id: format!("{}@{CRATE_PROTOCOL}{}", request.name, request.locked_version(version)).into(),
        resolution: LockfileResolution::Crate(resolution),
        resolved_via: RESOLVED_VIA.to_string(),
        normalized_bare_specifier: wanted_dependency.bare_specifier.clone(),
        alias: wanted_dependency.alias.clone(),
        policy_violation: None,
        package: ResolvedPackageInfo { manifest: Some(Arc::new(manifest)), ..Default::default() },
    }
}

fn into_resolve_error(report: miette::Report) -> ResolveError {
    let diagnostic: Box<dyn Diagnostic + Send + Sync> = report.into();
    diagnostic
}

#[cfg(test)]
mod tests;
