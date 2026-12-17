//! Adding a tool installed from a Python distribution:
//! `pnpm add --save-tool pypi:pre-commit`.

use super::{
    AddError,
    AddResolveInputs,
    aliasless::AliaslessDependency,
};
use pnpm_registry::RangeSpecStyle;
use pnpm_tool_protocol::{
    PYPI_PROTOCOL,
    PypiToolRequest,
    pypi_version_specifiers,
};

/// Name the dependency and the specifier `add` writes for a Python tool
/// request. Without specifiers, the newest release the index offers sets
/// them.
pub(super) async fn resolve_added_pypi_tool(
    alias: Option<&str>,
    request: PypiToolRequest<'_>,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<AliaslessDependency, AddError> {
    let name = request.normalized_name();
    let package_name = alias.unwrap_or(&name).to_string();
    super::tool::tool_dependency_groups(inputs.owned.dependency_groups.as_deref(), &package_name)?;
    let specifiers = match request.specifiers {
        "" => saved_specifiers(&newest_release(&name).await?, inputs.add.range_spec_style),
        // The install resolves the specifiers, and can reuse a release the
        // lockfile pins.
        specifiers => match pypi_version_specifiers(specifiers) {
            Ok(_) => specifiers.to_string(),
            Err(_) => return Err(AddError::InvalidPypiSpecifiers { name }),
        },
    };
    Ok(AliaslessDependency {
        package_name,
        manifest_specifier: format!("{PYPI_PROTOCOL}{name}@{specifiers}"),
        linked_manifest: None,
    })
}

/// The newest stable release of the distribution `name`.
async fn newest_release(name: &str) -> Result<String, AddError> {
    let builder =
        pnpm_pypi_tool::builder().map_err(|error| AddError::ResolvePypiTool(error.into()))?;
    let tool = builder
        .resolve(name, "")
        .await
        .map_err(|report| AddError::ResolvePypiTool(report.into()))?;
    Ok(tool.version)
}

/// The specifiers that pin `version` the way `style` asks. A release at or
/// above it is the default, as for a Python dependency.
fn saved_specifiers(version: &str, style: RangeSpecStyle) -> String {
    match style {
        RangeSpecStyle::Major | RangeSpecStyle::None => format!(">={version}"),
        RangeSpecStyle::Minor => format!("~={version}"),
        RangeSpecStyle::Patch | RangeSpecStyle::Exact => format!("=={version}"),
    }
}

#[cfg(test)]
mod tests;
