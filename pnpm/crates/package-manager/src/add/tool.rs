//! Adding a tool of the aqua registry: `pnpm add gh@aqua:cli/cli@2`.

use super::{
    AddError,
    AddResolveInputs,
    aliasless::AliaslessDependency,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_tool_protocol::RegistryToolRequest;

/// Resolve the version a registry tool request selects, and name the
/// dependency and the specifier `add` writes for it.
#[cfg(feature = "runtime-provisioning")]
pub(super) async fn resolve_added_tool(
    alias: Option<&str>,
    request: RegistryToolRequest<'_>,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<AliaslessDependency, AddError> {
    // Without an alias, the dependency takes the name the tool is locked
    // under: the last segment of its registry name.
    let package_name = alias.unwrap_or_else(|| request.short_name()).to_string();
    // Checked before anything is looked up or written, such as the catalog
    // entry that catalog mode adds.
    tool_dependency_groups(inputs.owned.dependency_groups.as_deref(), &package_name)?;
    let config = inputs.add.config;
    let (resolve, required) = config.tool_platforms();
    let resolver = pnpm_tool_registry_resolver::ToolRegistryResolver::new(
        std::sync::Arc::clone(&inputs.owned.http_client_arc),
        pnpm_tool_registry_resolver::GitHubAuth::from_strict_ssl(config.tls.strict_ssl),
    )
    .with_platforms(resolve, required);
    let cutoff = super::registry::add_pick_policy(inputs, request.name)?.published_by;
    let version =
        resolver.selected_version(&request, cutoff).await.map_err(AddError::ResolveTool)?;
    let requested = Some(request.selector).filter(|selector| !matches!(*selector, "" | "latest"));
    let selector = match version.parse::<node_semver::Version>() {
        Ok(version) => pnpm_resolving_npm_resolver::calc_version_range(
            &version,
            None,
            requested,
            inputs.add.range_spec_style,
        ),
        // A tag that is not a version is selected by name.
        Err(_) => version,
    };
    Ok(AliaslessDependency {
        package_name,
        manifest_specifier: request.with_selector(&selector),
        linked_manifest: None,
    })
}

#[cfg(not(feature = "runtime-provisioning"))]
pub(super) async fn resolve_added_tool(
    _alias: Option<&str>,
    _request: RegistryToolRequest<'_>,
    _inputs: &AddResolveInputs<'_, '_>,
) -> Result<AliaslessDependency, AddError> {
    Err(AddError::RuntimeProvisioningUnavailable)
}

/// The manifest groups a registry tool is written to. A tool is a
/// development dependency: any other group would be installed by the
/// consumers of a published package, with package managers that do not know
/// the `aqua:` protocol.
pub(super) fn tool_dependency_groups(
    requested: Option<&[DependencyGroup]>,
    package_name: &str,
) -> Result<Vec<DependencyGroup>, AddError> {
    match requested {
        None | Some([DependencyGroup::Dev]) => Ok(vec![DependencyGroup::Dev]),
        Some(_) => Err(AddError::ToolOutsideDevDependencies { name: package_name.to_string() }),
    }
}

#[cfg(test)]
mod tests;
