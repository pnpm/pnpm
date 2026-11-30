//! Adding a tool of the tool registry: `pnpm add gh@tool:cli/cli@2`.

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
    let config = inputs.add.config;
    let resolver = pnpm_tool_registry_resolver::ToolRegistryResolver::new(
        std::sync::Arc::clone(&inputs.owned.http_client_arc),
        config.tls.strict_ssl.unwrap_or(true),
    );
    let cutoff = super::registry::add_pick_policy(inputs, request.name)?.published_by;
    let summary = resolver.summary(&request, cutoff).await.map_err(AddError::ResolveTool)?;
    let requested = Some(request.selector).filter(|selector| !matches!(*selector, "" | "latest"));
    let selector = match summary.version.parse::<node_semver::Version>() {
        Ok(version) => pnpm_resolving_npm_resolver::calc_version_range(
            &version,
            None,
            requested,
            inputs.add.range_spec_style,
        ),
        // A tag that is not a version is selected by name.
        Err(_) => summary.version.clone(),
    };
    let package_name = match (alias, summary.commands.as_slice()) {
        (Some(alias), _) => alias.to_string(),
        (None, [command]) if pnpm_package_name::is_valid_dependency_alias(command) => {
            command.clone()
        }
        (None, _) => request.short_name().to_string(),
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
/// the `tool:` protocol.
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
