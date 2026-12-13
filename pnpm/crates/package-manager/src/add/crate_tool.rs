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
    crate_version_requirement,
};

/// Name the dependency and the specifier `add` writes for a crate tool
/// request. Without a requirement, the newest release in the Cargo index
/// sets it.
pub(super) async fn resolve_added_crate_tool(
    alias: Option<&str>,
    request: CrateToolRequest<'_>,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<AliaslessDependency, AddError> {
    let package_name = alias.unwrap_or(request.name).to_string();
    super::tool::tool_dependency_groups(inputs.owned.dependency_groups.as_deref(), &package_name)?;
    let requirement = match request.requirement {
        "" => saved_requirement(&newest_release(request.name).await?, inputs.add.range_spec_style),
        // The install resolves the requirement, and can reuse a release the
        // lockfile pins. An override can keep the install from reading it.
        requirement => match crate_version_requirement(requirement) {
            Ok(_) => requirement.to_string(),
            Err(_) => {
                return Err(AddError::InvalidCrateRequirement {
                    name: request.name.to_string(),
                    requirement: requirement.to_string(),
                });
            }
        },
    };
    Ok(AliaslessDependency {
        package_name,
        manifest_specifier: format!("{CRATE_PROTOCOL}{}@{requirement}", request.name),
        linked_manifest: None,
    })
}

/// The newest stable release of the crate `name` that `minimumReleaseAge`
/// admits.
async fn newest_release(name: &str) -> Result<String, AddError> {
    let builder =
        pnpm_crate_tool::builder().map_err(|error| AddError::ResolveCrateTool(error.into()))?;
    builder
        .latest_versions(name, &[""])
        .await
        .map_err(|report| AddError::ResolveCrateTool(report.into()))?
        .pop()
        .flatten()
        .ok_or_else(|| AddError::NoCrateRelease { name: name.to_string() })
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
