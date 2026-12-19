//! The resolver of `pypi:` dependencies.

use crate::{
    BIN_DIR,
    PYTHON_ENGINE,
    PypiEnvironment,
    builder,
    wheel_resolution,
};
use miette::{
    Diagnostic,
    miette,
};
use pnpm_lockfile::LockfileResolution;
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

/// The field of a resolved tool's manifest that holds its
/// [`PypiEnvironment`], for [`resolved_environment`] to read.
const ENVIRONMENT_FIELD: &str = "pypiEnvironment";

/// The `resolvedVia` of a Python distribution.
const RESOLVED_VIA: &str = "pypi-index";

/// Resolves `pypi:` dependencies through the registered
/// [`crate::PypiToolBuilder`].
#[derive(Debug, Default, Clone, Copy)]
pub struct PypiToolResolver {
    /// Resolve the environment of a locked tool again, at the release the
    /// lockfile records: the lockfile records it for other platforms than
    /// the ones this install resolves for.
    pub relock_environments: bool,
}

impl Resolver for PypiToolResolver {
    fn resolve<'a>(
        &'a self,
        wanted_dependency: &'a WantedDependency,
        opts: &'a ResolveOptions,
    ) -> ResolveFuture<'a> {
        Box::pin(self.resolve_tool(wanted_dependency, opts))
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

impl PypiToolResolver {
    async fn resolve_tool(
        self,
        wanted_dependency: &WantedDependency,
        opts: &ResolveOptions,
    ) -> Result<Option<ResolveResult>, ResolveError> {
        let Some(request) =
            wanted_dependency.bare_specifier.as_deref().and_then(PypiToolRequest::parse)
        else {
            return Ok(None);
        };
        let name = request.normalized_name();
        let mut specifiers = request.specifiers.to_string();
        if let Some(kept) = kept_tool(&opts.refresh) {
            if !self.relock_environments {
                return Ok(Some(kept.into_result(wanted_dependency, &name)));
            }
            specifiers = format!("=={}", kept.version);
        }
        let builder = builder().map_err(|error| Box::new(error) as ResolveError)?;
        let tool = builder.resolve(&name, &specifiers).await.map_err(into_resolve_error)?;
        let wheels = tool.environment.tool_wheels(&name, &tool.version).to_vec();
        let resolution = wheel_resolution(wheels)
            .ok_or_else(|| miette!("the resolution of Python tool {name} pins no wheel of it"))
            .map_err(into_resolve_error)?;
        let resolved = Resolved {
            version: &tool.version,
            python: &tool.environment.python,
            resolution,
            environment: Some(&tool.environment),
        };
        Ok(Some(resolved.into_result(wanted_dependency, &name)))
    }
}

/// A release of a tool, with what its lockfile entry records.
struct Resolved<'a> {
    version: &'a str,
    python: &'a str,
    resolution: LockfileResolution,
    /// The environment, for a tool this install resolved. A locked tool
    /// keeps the one the lockfile records.
    environment: Option<&'a PypiEnvironment>,
}

/// The locked release of the tool, which the resolver returns as it is
/// unless an update runs or the walk reopened this edge.
fn kept_tool(refresh: &ResolutionRefreshOptions) -> Option<Resolved<'_>> {
    if refresh.update != UpdateBehavior::Off
        || refresh.update_checksums
        || refresh.repick_current_version
    {
        return None;
    }
    let current = refresh.current_pkg.as_ref()?;
    current.resolution.pypi_wheels()?;
    let python = current.manifest
        .as_ref()?
        .get("engines")?
        .get(PYTHON_ENGINE)?
        .as_str()?;
    Some(Resolved {
        version: current.version.as_deref()?,
        python,
        resolution: current.resolution.clone(),
        environment: None,
    })
}

impl Resolved<'_> {
    fn into_result(self, wanted_dependency: &WantedDependency, name: &str) -> ResolveResult {
        // The commands are known once the environment is installed, and the
        // build names them in its own manifest. This one says only that
        // there are some, which is what the lockfile records.
        let mut manifest = serde_json::json!({
            "name": name,
            "version": self.version,
            "directories": { "bin": BIN_DIR },
            "engines": { PYTHON_ENGINE: self.python },
        });
        if let Some(environment) = self.environment {
            manifest[ENVIRONMENT_FIELD] =
                serde_json::to_value(environment).expect("an environment is JSON");
        }
        ResolveResult {
            id: format!("{name}@{PYPI_PROTOCOL}{}", self.version).into(),
            resolution: self.resolution,
            resolved_via: RESOLVED_VIA.to_string(),
            normalized_bare_specifier: wanted_dependency.bare_specifier.clone(),
            alias: wanted_dependency.alias.clone(),
            policy_violation: None,
            package: ResolvedPackageInfo {
                manifest: Some(Arc::new(manifest)),
                ..Default::default()
            },
        }
    }
}

/// The environment this install resolved for the tool with `manifest`, or
/// `None` for a tool it kept as the lockfile records it.
#[must_use]
pub fn resolved_environment(manifest: &serde_json::Value) -> Option<PypiEnvironment> {
    serde_json::from_value(manifest.get(ENVIRONMENT_FIELD)?.clone()).ok()
}

fn into_resolve_error(report: miette::Report) -> ResolveError {
    let diagnostic: Box<dyn Diagnostic + Send + Sync> = report.into();
    diagnostic
}

#[cfg(test)]
mod tests;
