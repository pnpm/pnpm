use super::{
    AddError,
    AddResolveInputs,
    manifest::merge_catalogs,
    range_fallback::override_specifier,
    specifier::{
        ResolvedAddedDependency,
        declared_specifier,
    },
};
use pnpm_catalogs_protocol_parser::parse_catalog_protocol;
use pnpm_catalogs_resolver::{
    CatalogAnchor,
    CatalogResolutionResult,
    WantedDependency,
    resolve_from_catalog,
};
use pnpm_catalogs_types::Catalogs;
use pnpm_package_manifest::PackageManifest;
use std::borrow::Cow;

/// Reject a `catalog:` reference that would not resolve once the catalog edits
/// of this add are written, so a failed add leaves the workspace unchanged.
pub(super) fn validate_catalog_references(
    dependencies: &[ResolvedAddedDependency],
    types_dependencies: &[ResolvedAddedDependency],
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
) -> Result<(), AddError> {
    let mut planned_catalogs = Cow::Borrowed(inputs.catalogs);
    for dependency in dependencies
        .iter()
        .chain(types_dependencies)
        .filter(|dependency| !dependency.updated_catalogs.is_empty())
    {
        merge_catalogs(planned_catalogs.to_mut(), &dependency.updated_catalogs);
    }
    let updates_catalogs = matches!(planned_catalogs, Cow::Owned(_));
    for dependency in
        dependencies.iter().filter(|dependency| dependency.updated_catalogs.is_empty())
    {
        validate_catalog_reference(
            dependency,
            manifest,
            inputs,
            &planned_catalogs,
            updates_catalogs,
        )?;
    }
    Ok(())
}

fn validate_catalog_reference(
    dependency: &ResolvedAddedDependency,
    manifest: &PackageManifest,
    inputs: &AddResolveInputs<'_, '_>,
    planned_catalogs: &Catalogs,
    updates_catalogs: bool,
) -> Result<(), AddError> {
    let Some(requested) = parse_catalog_protocol(&dependency.manifest_specifier) else {
        return Ok(());
    };
    let alias = &dependency.package_name;
    let previous = declared_specifier(manifest, alias);
    let previous = previous.as_deref().and_then(parse_catalog_protocol);
    if let Some(target) = inputs.owned.save_catalog_name
        .as_deref()
        .filter(|name| previous.is_none() && name.trim() != requested)
    {
        check_catalog_entry(alias.clone(), target, planned_catalogs)?;
    }
    let prunes_previous =
        inputs.add.config.catalog_prune && previous.is_some_and(|name| name != requested);
    // Without a catalog change, a `readPackage` hook can still replace the reference.
    if !updates_catalogs && !prunes_previous {
        return Ok(());
    }
    let Err(error) = check_catalog_entry(alias.clone(), requested, planned_catalogs) else {
        return Ok(());
    };
    // An override replaces the reference before install resolves it.
    let declared = (alias.as_str(), dependency.manifest_specifier.as_str());
    if override_specifier(declared, manifest, inputs)?.is_some() { Ok(()) } else { Err(error) }
}

fn check_catalog_entry(
    alias: String,
    catalog_name: &str,
    catalogs: &Catalogs,
) -> Result<(), AddError> {
    let wanted = WantedDependency { alias, bare_specifier: format!("catalog:{catalog_name}") };
    match resolve_from_catalog(catalogs, &wanted, CatalogAnchor::AsWritten) {
        CatalogResolutionResult::Misconfiguration(invalid) => {
            Err(AddError::CatalogReference(invalid.error))
        }
        CatalogResolutionResult::Found(_) | CatalogResolutionResult::Unused => Ok(()),
    }
}
