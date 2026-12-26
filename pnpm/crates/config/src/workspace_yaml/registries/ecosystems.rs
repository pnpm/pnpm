//! Ecosystem index declarations and exclusive Python package routing.

use super::{
    super::LoadWorkspaceYamlError,
    Ecosystem,
    EcosystemIndex,
    RegistryDeclaration,
    RegistryLookups,
    quote_and_join,
};
use crate::workspace_yaml::credentials::redact_registry_url;
use indexmap::IndexMap;
use pnpm_lockfile::RegistryOptions;
use pnpm_network::normalize_registry_url;
use std::collections::{
    BTreeMap,
    BTreeSet,
};

/// What the map has declared for each ecosystem other than npm, so the rules
/// that span entries are checked once the whole map has been read: one index
/// is declared once, and pnpm resolves Cargo dependencies from a single
/// sparse index.
#[derive(Default)]
pub(super) struct DeclaredIndexes {
    urls: BTreeMap<Ecosystem, Vec<EcosystemIndex>>,
}

impl DeclaredIndexes {
    pub(super) fn add(
        &mut self,
        registry: &str,
        declaration: &RegistryDeclaration,
    ) -> Result<(), LoadWorkspaceYamlError> {
        let ecosystem = declaration.ecosystem();
        if ecosystem != Ecosystem::Pypi && declaration.packages.is_some() {
            return Err(LoadWorkspaceYamlError::InvalidPythonRegistryPackages {
                registry: redact_registry_url(registry),
                reason: "packages is only supported for pypi registries".to_string(),
            });
        }
        if ecosystem == Ecosystem::Npm {
            return Ok(());
        }
        if let Some(field) = npm_only_field(declaration) {
            return Err(LoadWorkspaceYamlError::EcosystemRegistryDeclaresNpmField {
                registry: redact_registry_url(registry),
                ecosystem: ecosystem.to_string(),
                field: field.to_owned(),
            });
        }
        let normalized = normalize_registry_url(registry);
        let declared = self.urls.entry(ecosystem).or_default();
        if declared
            .iter()
            .any(|index| index.url == normalized)
        {
            return Err(LoadWorkspaceYamlError::EcosystemIndexDeclaredTwice {
                ecosystem: ecosystem.to_string(),
                registry: redact_registry_url(&normalized),
            });
        }
        declared.push(EcosystemIndex {
            url: normalized.into_owned(),
            packages: declaration.packages.clone(),
        });
        Ok(())
    }

    pub(super) fn finish(&self) -> Result<(), LoadWorkspaceYamlError> {
        match self.urls.get(&Ecosystem::Cargo) {
            Some(urls) if urls.len() > 1 => Err(LoadWorkspaceYamlError::CargoIndexDeclaredTwice {
                registries: quote_and_join(urls.iter().map(|index| index.url.as_str())),
            }),
            _ => super::python::validate_routes(
                self.urls.get(&Ecosystem::Pypi).map_or_default(Vec::as_slice),
            ),
        }
    }
}

/// The first npm-only field in a registry declaration.
fn npm_only_field(declaration: &RegistryDeclaration) -> Option<&'static str> {
    [
        ("scopes", declaration.scopes.is_some()),
        ("prefix", declaration.prefixes.prefix.is_some()),
        ("aliases", !declaration.prefixes.aliases.is_empty()),
        ("serverType", declaration.server_type.is_some()),
        ("missingTime", declaration.publication_time.missing_time.is_some()),
        ("supportsTimeField", declaration.publication_time.supports_time_field.is_some()),
    ]
    .into_iter()
    .find_map(|(field, is_set)| is_set.then_some(field))
}

/// Record a non-npm entry's index, answering whether it was one.
#[cfg_attr(
    dylint_lib = "perfectionist",
    expect(
        perfectionist::needless_borrowed_parameters,
        reason = "the URL is copied only for non-npm entries, and the caller keeps using its own copy"
    )
)]
pub(super) fn collect_index(
    indexes_by_ecosystem: &mut BTreeMap<Ecosystem, Vec<EcosystemIndex>>,
    normalized: &str,
    declaration: &RegistryDeclaration,
) -> bool {
    let ecosystem = declaration.ecosystem();
    if ecosystem == Ecosystem::Npm {
        return false;
    }
    indexes_by_ecosystem
        .entry(ecosystem)
        .or_default()
        .push(EcosystemIndex {
            url: normalized.to_owned(),
            packages: declaration.packages.clone(),
        });
    true
}

/// Declare each ecosystem's indexes and package routes back into `registries`.
pub(super) fn extend_with_indexes(
    declarations: &mut IndexMap<String, RegistryDeclaration>,
    indexes_by_ecosystem: &BTreeMap<Ecosystem, Vec<EcosystemIndex>>,
) {
    for (&ecosystem, indexes) in indexes_by_ecosystem {
        for index in indexes {
            let declaration = declarations.entry(index.url.clone()).or_default();
            declaration.ecosystem = Some(ecosystem);
            declaration.packages.clone_from(&index.packages);
        }
    }
}

/// Give every URL this layer declares the role this layer gives it, taking it
/// from whatever role an earlier layer had given it.
///
/// Each layer's `registries` is validated on its own, so nothing stops the
/// machine and the repository from disagreeing about what one URL serves.
/// Merging the lookups field by field would then leave the URL in both roles
/// at once: `cargo_index_url` and `python_indexes` could answer with the same
/// URL, extending with the indexes would fold two ecosystems into one declaration,
/// and an npm route declared later would be deleted as though it were stale.
///
/// Applied before the layer's own lookups are merged in, so only the earlier
/// roles are dropped.
pub fn take_roles_from_earlier_layers(
    registries_by_scope: &mut BTreeMap<String, String>,
    registries_by_prefix: &mut BTreeMap<String, String>,
    registry_options_by_url: &mut BTreeMap<String, RegistryOptions>,
    indexes_by_ecosystem: &mut BTreeMap<Ecosystem, Vec<EcosystemIndex>>,
    layer: &RegistryLookups,
) {
    let declared_as_index: BTreeSet<&str> = layer.indexes_by_ecosystem
        .values()
        .flatten()
        .map(|index| index.url.as_str())
        .collect();
    let declared_at_all: BTreeSet<String> = declared_as_index
        .iter()
        .map(|registry| (*registry).to_owned())
        .chain(layer.registries_by_scope.values().cloned())
        .chain(
            layer.registries_by_prefix
                .values()
                .map(|registry| normalize_registry_url(registry))
                .map(std::borrow::Cow::into_owned),
        )
        .chain(layer.registry_options_by_url.keys().cloned())
        .chain(layer.default_registry.clone())
        .collect();
    if declared_at_all.is_empty() {
        return;
    }
    for indexes in indexes_by_ecosystem.values_mut() {
        indexes.retain(|registry| !declared_at_all.contains(registry.url.as_str()));
    }
    indexes_by_ecosystem.retain(|_, indexes| !indexes.is_empty());
    if declared_as_index.is_empty() {
        return;
    }
    // A URL this layer serves to another ecosystem routes no npm packages.
    registries_by_scope.retain(|_, registry| !declared_as_index.contains(registry.as_str()));
    registries_by_prefix.retain(|_, registry| {
        !declared_as_index.contains(normalize_registry_url(registry).as_ref())
    });
    registry_options_by_url.retain(|registry, _| !declared_as_index.contains(registry.as_str()));
}

/// Whether `registry` is an index of an ecosystem other than npm, comparing
/// the normalized URL because a declaration's key is normalized and a
/// `namedRegistries` alias is kept as written.
#[must_use]
pub fn serves_another_ecosystem(
    indexes_by_ecosystem: &BTreeMap<Ecosystem, Vec<EcosystemIndex>>,
    registry: &str,
) -> bool {
    let normalized = normalize_registry_url(registry);
    indexes_by_ecosystem
        .values()
        .flatten()
        .any(|index| index.url == normalized)
}
