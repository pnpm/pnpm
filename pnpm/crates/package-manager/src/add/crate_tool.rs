//! Adding a tool built from a crate: `pnpm add --save-tool crate:cargo-nextest`.

use super::{
    AddError,
    AddResolveInputs,
    aliasless::AliaslessDependency,
};
use pnpm_registry::RangeSpecStyle;
use pnpm_tool_protocol::{
    CRATE_PROTOCOL,
    CrateToolRequest,
};

/// Pick the release a crate tool request selects from the Cargo index, and
/// name the dependency and the specifier `add` writes for it.
pub(super) async fn resolve_added_crate_tool(
    alias: Option<&str>,
    request: CrateToolRequest<'_>,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<AliaslessDependency, AddError> {
    let package_name = alias.unwrap_or(request.name).to_string();
    super::tool::tool_dependency_groups(inputs.owned.dependency_groups.as_deref(), &package_name)?;
    let builder =
        pnpm_crate_tool::builder().map_err(|error| AddError::ResolveCrateTool(error.into()))?;
    let version = builder
        .latest_versions(request.name, &[request.requirement])
        .await
        .map_err(|report| AddError::ResolveCrateTool(report.into()))?
        .pop()
        .flatten()
        .ok_or_else(|| AddError::NoMatchingCrateRelease {
            name: request.name.to_string(),
            requirement: request.requirement.to_string(),
        })?;
    let requirement = match request.requirement {
        "" => saved_requirement(&version, inputs.add.range_spec_style),
        requirement => requirement.to_string(),
    };
    Ok(AliaslessDependency {
        package_name,
        manifest_specifier: format!("{CRATE_PROTOCOL}{}@{requirement}", request.name),
        linked_manifest: None,
    })
}

/// A complete bare version of a crate tool is an exact pin, as it is for
/// `cargo install`.
fn saved_requirement(version: &str, style: RangeSpecStyle) -> String {
    match style {
        RangeSpecStyle::Major | RangeSpecStyle::None => format!("^{version}"),
        RangeSpecStyle::Minor => format!("~{version}"),
        RangeSpecStyle::Patch => version.to_string(),
        RangeSpecStyle::Exact => format!("={version}"),
    }
}
