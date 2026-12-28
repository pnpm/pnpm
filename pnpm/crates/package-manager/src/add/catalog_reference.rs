use super::{
    AddError,
    specifier::{
        ResolvedAddedDependency,
        declared_specifier,
    },
};
use crate::{
    InstallError,
    install_with_fresh_lockfile::effective_importer_manifest,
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
use pnpm_package_manifest::PackageManifest;

/// A dependency requested through a `catalog:` reference whose entry the add
/// does not write itself.
pub(super) struct CatalogReference {
    alias: String,
    /// The entry in the save catalog, when that catalog differs from the
    /// referenced one and no previous reference takes precedence over it.
    other_save_catalog: Option<WantedDependency>,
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
                .map(|name| WantedDependency {
                    alias: dependency.package_name.clone(),
                    bare_specifier: format!("catalog:{name}"),
                }),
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
        if let Some(wanted) = &reference.other_save_catalog {
            check_catalog_entry(wanted, plan.catalogs)?;
        }
    }
    // Without a catalog change, a `readPackage` hook can still replace the reference.
    let aliases: Vec<&str> = references
        .iter()
        .filter(|reference| plan.has_edits || reference.prunes_previous)
        .map(|reference| reference.alias.as_str())
        .collect();
    if check_declared_references(manifest, &aliases, plan.catalogs).is_ok() {
        return Ok(());
    }
    let project_dir = manifest
        .path()
        .parent()
        .expect("manifest path always has a parent dir");
    let lockfile_dir = crate::install::lockfile_root_dir(plan.config, project_dir)
        .map_err(AddError::FindWorkspaceDir)?;
    let effective =
        effective_importer_manifest(plan.config, plan.catalogs, &lockfile_dir, manifest)
            .map_err(Box::new)
            .map_err(InstallError::WithFreshLockfile)
            .map_err(AddError::Install)?;
    check_declared_references(&effective, &aliases, plan.catalogs)
}

fn check_declared_references(
    manifest: &PackageManifest,
    aliases: &[&str],
    catalogs: &Catalogs,
) -> Result<(), AddError> {
    for alias in aliases {
        if let Some(bare_specifier) = declared_specifier(manifest, alias) {
            let wanted = WantedDependency { alias: (*alias).to_string(), bare_specifier };
            check_catalog_entry(&wanted, catalogs)?;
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
