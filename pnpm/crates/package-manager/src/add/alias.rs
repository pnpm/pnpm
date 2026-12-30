use super::{
    AddError,
    AddResolveInputs,
    range_fallback::workspace_range_fallback,
    range_style::redeclared_specifier,
    registry::{
        PreviousDeclaration,
        project_latest_fallback,
    },
    specifier::{
        ProtocolSelector,
        SaveSpecifier,
        explicit_registry_save_specifier,
        resolve_fallback_range,
    },
};
use pnpm_package_manifest::PackageManifest;

/// The package an `<alias>@npm:<name>[@<spec>]` selector installs.
pub(super) struct NpmAliasTarget {
    name: String,
    spec: Option<String>,
}

pub(super) async fn npm_alias_save_specifier(
    alias: &str,
    target: NpmAliasTarget,
    prev_specifier: Option<&str>,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<SaveSpecifier, AddError> {
    let name = target.name.as_str();
    let previous_specifier =
        prev_specifier.and_then(|previous| previous_npm_alias_specifier(previous, name));
    let target_specifier = target.spec
        .as_deref()
        .filter(|spec| !spec.is_empty());
    if target_specifier.is_none()
        && let Some(previous_specifier) = previous_specifier.as_deref()
    {
        let declared = format!("npm:{name}@{previous_specifier}");
        return redeclared_specifier(alias, &declared, manifest, inputs).await;
    }
    // Overrides match an alias by its manifest key, not by its target, so
    // only the workspace range applies here.
    let fallback = target_specifier
        .is_none()
        .then(|| workspace_range_fallback(name, inputs))
        .flatten();
    let mut saved = match fallback {
        Some(range) => resolve_fallback_range(name, &range, manifest, inputs).await?,
        None => {
            explicit_registry_save_specifier(
                name,
                target_specifier.unwrap_or_else(|| inputs.add.config.default_tag()),
                PreviousDeclaration {
                    specifier: previous_specifier.as_deref(),
                    latest_fallback: project_latest_fallback(
                        (alias, name),
                        prev_specifier,
                        manifest,
                        inputs,
                    ),
                },
                manifest,
                inputs,
            )
            .await?
        }
    };
    saved.specifier = format!("npm:{name}@{}", saved.specifier);
    Ok(saved)
}

pub(super) fn npm_alias_target(package_selector: &str) -> Result<Option<NpmAliasTarget>, AddError> {
    let parsed = pnpm_resolving_parse_wanted_dependency::parse_wanted_dependency(package_selector);
    if parsed.alias.is_none() {
        return Ok(None);
    }
    let Some(specifier) = parsed.bare_specifier.filter(|specifier| specifier.starts_with("npm:"))
    else {
        return Ok(None);
    };
    Ok(match ProtocolSelector::parse(&specifier)? {
        Some(ProtocolSelector::Npm { name, spec }) => Some(NpmAliasTarget { name, spec }),
        _ => None,
    })
}

fn previous_npm_alias_specifier(previous: &str, name: &str) -> Option<String> {
    match ProtocolSelector::parse(previous).ok().flatten()? {
        ProtocolSelector::Npm { name: previous_name, spec } if previous_name == name => spec,
        _ => None,
    }
}
