use super::{
    AddError,
    range_fallback::versions_overrider,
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
use pnpm_config::Config;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use serde_json::Value;

/// A dependency requested through a `catalog:` reference whose entry the add
/// does not write itself.
pub(super) struct CatalogReference {
    alias: String,
    /// The save catalog, when it differs from the referenced one and no
    /// previous reference takes precedence over it.
    other_save_catalog: Option<String>,
    prunes_previous: bool,
}

impl CatalogReference {
    /// `manifest` is the project manifest before the add changes it.
    pub(super) fn new(
        dependency: &ResolvedAddedDependency,
        manifest: &PackageManifest,
        save_catalog_name: Option<&str>,
        config: &Config,
    ) -> Option<Self> {
        if !dependency.updated_catalogs.is_empty() {
            return None;
        }
        let requested = parse_catalog_protocol(&dependency.manifest_specifier)?;
        let previous = declared_specifier(manifest, &dependency.package_name);
        let previous = previous.as_deref().and_then(parse_catalog_protocol);
        Some(Self {
            alias: dependency.package_name.clone(),
            other_save_catalog: save_catalog_name
                .filter(|name| previous.is_none() && name.trim() != requested)
                .map(ToString::to_string),
            prunes_previous: config.catalog_prune && previous.is_some_and(|name| name != requested),
        })
    }
}

/// The workspace catalogs once the edits of the whole add are written.
#[derive(Clone, Copy)]
pub(super) struct CatalogPlan<'a> {
    pub(super) config: &'a Config,
    pub(super) catalogs: &'a Catalogs,
    pub(super) has_edits: bool,
}

/// Reject `references` that install could not resolve from the updated
/// `manifest`, so a failed add leaves the workspace catalogs unchanged.
pub(super) fn validate_catalog_references(
    manifest: &PackageManifest,
    references: &[CatalogReference],
    plan: CatalogPlan<'_>,
) -> Result<(), AddError> {
    for reference in references {
        if let Some(name) = &reference.other_save_catalog {
            let wanted = WantedDependency {
                alias: reference.alias.clone(),
                bare_specifier: format!("catalog:{name}"),
            };
            check_catalog_entry(&wanted, plan.catalogs)?;
        }
    }
    // Without a catalog change, a `readPackage` hook can still replace the reference.
    let aliases: Vec<&str> = references
        .iter()
        .filter(|reference| plan.has_edits || reference.prunes_previous)
        .map(|reference| reference.alias.as_str())
        .collect();
    let Err(error) = check_declared_references(manifest.value(), &aliases, plan.catalogs) else {
        return Ok(());
    };
    let project_dir = manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir");
    let Some(overrider) = versions_overrider(plan.config, plan.catalogs, project_dir)? else {
        return Err(error);
    };
    let mut overridden = manifest.value().clone();
    overrider.apply_to_value(&mut overridden, Some(project_dir));
    check_declared_references(&overridden, &aliases, plan.catalogs)
}

fn check_declared_references(
    manifest: &Value,
    aliases: &[&str],
    catalogs: &Catalogs,
) -> Result<(), AddError> {
    for group in [
        DependencyGroup::Optional,
        DependencyGroup::Prod,
        DependencyGroup::Dev,
        DependencyGroup::Peer,
    ] {
        let Some(dependencies) = manifest.get::<&str>(group.into()) else { continue };
        for alias in aliases {
            if let Some(specifier) = dependencies.get(alias).and_then(Value::as_str) {
                let wanted = WantedDependency {
                    alias: (*alias).to_string(),
                    bare_specifier: specifier.to_string(),
                };
                check_catalog_entry(&wanted, catalogs)?;
            }
        }
    }
    Ok(())
}

fn check_catalog_entry(wanted: &WantedDependency, catalogs: &Catalogs) -> Result<(), AddError> {
    match resolve_from_catalog(catalogs, wanted, CatalogAnchor::AsWritten) {
        CatalogResolutionResult::Misconfiguration(invalid) => {
            Err(AddError::CatalogReference(invalid.error))
        }
        CatalogResolutionResult::Found(_) | CatalogResolutionResult::Unused => Ok(()),
    }
}
