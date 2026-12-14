use super::PackageManifest;
use pnpm_resolving_npm_resolver::parse_jsr_specifier_to_registry_package_spec;
use pnpm_tool_protocol::CrateToolRequest;

/// The name the registry serves `bare_specifier` under, whatever alias
/// the manifest declares it with.
pub(super) fn registry_package_name(alias: &str, bare_specifier: &str) -> String {
    if let Some(request) = CrateToolRequest::parse(bare_specifier) {
        return request.name.to_string();
    }
    // A malformed `jsr:` specifier keeps its alias: resolving it reports
    // the error.
    if let Ok(Some(jsr)) =
        parse_jsr_specifier_to_registry_package_spec(bare_specifier, Some(alias), "latest")
    {
        return jsr.spec.name;
    }
    PackageManifest::resolve_registry_dependency(alias, bare_specifier).0.to_string()
}

#[cfg(test)]
mod tests;
