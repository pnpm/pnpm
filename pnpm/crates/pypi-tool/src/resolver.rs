//! The resolver of `pypi:` dependencies.

use crate::{
    BIN_DIR,
    builder,
};
use miette::Diagnostic;
use pnpm_lockfile::{
    LockfileResolution,
    PypiResolution,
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
    PYPI_PROTOCOL,
    PypiToolRequest,
};
use std::sync::Arc;

/// The `resolvedVia` of a Python distribution.
const RESOLVED_VIA: &str = "pypi-index";

/// Resolves `pypi:` dependencies through the registered
/// [`crate::PypiToolBuilder`].
#[derive(Debug, Default, Clone, Copy)]
pub struct PypiToolResolver;

impl Resolver for PypiToolResolver {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        Box::pin(resolve(wanted_dependency, opts))
    }

    /// Claims a `pypi:` dependency without naming a latest release, so no
    /// later resolver reads the specifier as its own.
    fn resolve_latest<'a>(
        &'a self,
        query: &'a LatestQuery,
        _opts: &'a ResolveOptions,
    ) -> ResolveLatestFuture<'a> {
        let claimed = query.wanted_dependency.bare_specifier
            .as_deref()
            .and_then(PypiToolRequest::parse)
            .map(|_| LatestInfo::default());
        Box::pin(async move { Ok(claimed) })
    }
}

async fn resolve(
    wanted_dependency: &WantedDependency,
    opts: &ResolveOptions,
) -> Result<Option<ResolveResult>, ResolveError> {
    let Some(request) =
        wanted_dependency.bare_specifier.as_deref().and_then(PypiToolRequest::parse)
    else {
        return Ok(None);
    };
    let name = request.normalized_name();
    if let Some((version, resolution)) = kept_tool(&opts.refresh) {
        return Ok(Some(resolved(wanted_dependency, &name, version, resolution.clone())));
    }
    let builder = builder().map_err(|error| Box::new(error) as ResolveError)?;
    let tool = builder.resolve(&name, request.specifiers).await.map_err(into_resolve_error)?;
    Ok(Some(resolved(wanted_dependency, &name, &tool.version, tool.resolution)))
}

/// The locked release of the tool, which the resolver returns as it is
/// unless an update runs or the walk reopened this edge.
fn kept_tool(refresh: &ResolutionRefreshOptions) -> Option<(&str, &PypiResolution)> {
    if refresh.update != UpdateBehavior::Off
        || refresh.update_checksums
        || refresh.repick_current_version
    {
        return None;
    }
    let current = refresh.current_pkg.as_ref()?;
    let LockfileResolution::Pypi(resolution) = &current.resolution else { return None };
    Some((current.version.as_deref()?, resolution))
}

fn resolved(
    wanted_dependency: &WantedDependency,
    name: &str,
    version: &str,
    resolution: PypiResolution,
) -> ResolveResult {
    // The commands are known once the environment is installed, and the
    // build names them in its own manifest. This one says only that there
    // are some, which is what the lockfile records.
    let manifest = serde_json::json!({
        "name": name,
        "version": version,
        "directories": { "bin": BIN_DIR },
    });
    ResolveResult {
        id: format!("{name}@{PYPI_PROTOCOL}{version}").into(),
        resolution: LockfileResolution::Pypi(resolution),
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
