use pnpm_catalogs_protocol_parser::parse_catalog_protocol;
use pnpm_catalogs_types::{
    Catalogs,
    DEFAULT_CATALOG_NAME,
};

use super::{
    BatchReplaceMode,
    ManifestBatch,
    mapping::{
        Target,
        target_map,
        target_map_mut,
    },
    remove_mapping_entries,
    remove_top_level_block,
    scanning::mapping_keys,
};
use crate::{
    model::Manifest,
    render,
};
use indexmap::IndexMap;

pub(crate) fn edit_catalog_option(
    manifest: &mut Manifest,
    option: &str,
    value: &serde_json::Value,
) -> bool {
    let path = &["catalog"][..];
    if !value.is_null() {
        return super::nested::set_nested_entry(
            manifest,
            path,
            option,
            (&value.to_string(), value),
        );
    }
    let text = manifest.document.text();
    let updated = remove_mapping_entries(text, path, &[option.to_string()]);
    if updated == text {
        return false;
    }
    manifest.document.set_text(updated);
    true
}

/// Merge `updated` into `manifest`'s catalog blocks. Returns whether anything
/// changed.
pub(crate) fn add_catalogs(
    manifest: &mut Manifest,
    updated: &Catalogs,
) -> Result<bool, Box<yamlpatch::Error>> {
    if updated.values().all(std::collections::BTreeMap::is_empty) {
        return Ok(false);
    }
    let mut batch = ManifestBatch::new(manifest);
    let mut fallbacks = Vec::new();
    let mut changed = false;
    for (catalog_name, entries) in updated {
        for (dep, specifier) in entries {
            changed |= upsert_catalog_in_batch(
                &mut batch,
                manifest,
                catalog_name,
                dep,
                specifier,
                &mut fallbacks,
            );
        }
    }
    batch.finish(manifest, &fallbacks)?;
    Ok(changed)
}

fn upsert_catalog_in_batch(
    batch: &mut ManifestBatch,
    manifest: &mut Manifest,
    catalog_name: &str,
    dep: &str,
    specifier: &str,
    fallbacks: &mut Vec<(Vec<String>, String, String)>,
) -> bool {
    let is_default = catalog_name == DEFAULT_CATALOG_NAME;
    let Some(target) = find_existing_catalog_target(manifest, is_default, catalog_name) else {
        create_catalog_target_in_batch(batch, manifest, is_default, catalog_name, dep, specifier);
        return true;
    };
    if target_map(&manifest.catalogs, &target).get(dep).map(String::as_str) == Some(specifier) {
        return false;
    }
    let path = target.path();
    let rendered = render::render_value(specifier);
    if batch.upsert_leaf(&path, dep, &rendered, BatchReplaceMode::ReplaceScalar).is_none() {
        let owned_path = path
            .iter()
            .map(ToString::to_string)
            .collect();
        fallbacks.push((owned_path, dep.to_string(), specifier.to_string()));
    }
    target_map_mut(&mut manifest.catalogs, &target).insert(dep.to_string(), specifier.to_string());
    true
}

fn find_existing_catalog_target(
    manifest: &Manifest,
    is_default: bool,
    catalog_name: &str,
) -> Option<Target> {
    if is_default {
        if manifest.catalogs.default.is_some() {
            return Some(Target::Shorthand(manifest.document.sections.catalog()));
        }
        return manifest.catalogs.named
            .as_ref()
            .is_some_and(|named| named.contains_key(DEFAULT_CATALOG_NAME))
            .then(|| Target::Named(DEFAULT_CATALOG_NAME.to_string()));
    }
    manifest.catalogs.named
        .as_ref()
        .is_some_and(|named| named.contains_key(catalog_name))
        .then(|| Target::Named(catalog_name.to_string()))
}

fn create_catalog_target_in_batch(
    batch: &mut ManifestBatch,
    manifest: &mut Manifest,
    is_default: bool,
    catalog_name: &str,
    dep: &str,
    specifier: &str,
) {
    let rendered = render::render_value(specifier);
    if is_default {
        batch.upsert_leaf(&["catalog"], dep, &rendered, BatchReplaceMode::ReplaceScalar);
        manifest.catalogs.default =
            Some(IndexMap::from([(dep.to_string(), specifier.to_string())]));
        return;
    }
    batch.upsert_leaf(&["catalogs", catalog_name], dep, &rendered, BatchReplaceMode::ReplaceScalar);
    manifest.catalogs.named
        .get_or_insert_with(IndexMap::new)
        .insert(
            catalog_name.to_string(),
            IndexMap::from([(dep.to_string(), specifier.to_string())]),
        );
}

/// Raw dependency specifiers per package name, collected from every
/// workspace project manifest plus the workspace manifest's own
/// `overrides:` values. The upstream `packageReferences` map: a catalog
/// entry survives the cleanup pass only when this map holds a
/// `catalog:` reference for its package.
pub(crate) type CatalogReferences =
    std::collections::BTreeMap<String, std::collections::BTreeSet<String>>;

/// The `catalog.unused: prune` pass: drop catalog entries that no
/// collected reference names. A default-catalog entry survives via a
/// reference to the default catalog; a named-catalog entry survives via
/// a reference to its catalog or to the default one. Emptied blocks are
/// dropped whole. Returns whether anything changed.
pub(crate) fn remove_unused_catalogs(
    manifest: &mut Manifest,
    references: &CatalogReferences,
) -> bool {
    remove_unused_default_catalog(manifest, references)
        | remove_unused_named_catalogs(manifest, references)
}

fn is_referenced(references: &CatalogReferences, pkg: &str, catalog_names: &[&str]) -> bool {
    references
        .get(pkg)
        .is_some_and(|specifiers| {
            specifiers
                .iter()
                .filter_map(|specifier| parse_catalog_protocol(specifier))
                .any(|catalog_name| catalog_names.contains(&catalog_name))
        })
}

fn remove_unused_default_catalog(manifest: &mut Manifest, references: &CatalogReferences) -> bool {
    let Some(catalog) = manifest.catalogs.default.as_ref() else { return false };
    let to_remove: Vec<String> = catalog
        .keys()
        .filter(|pkg| !is_referenced(references, pkg, &[DEFAULT_CATALOG_NAME]))
        .cloned()
        .collect();
    let path = manifest.document.sections.catalog();
    if super::scanning::unsupported_nested_map(manifest.document.text(), path) {
        return false;
    }
    if to_remove.len() == catalog.len() {
        return clear_default_catalog(manifest, path);
    }
    if to_remove.is_empty() || !has_removable_entries(manifest.document.text(), path) {
        return false;
    }
    manifest.document.set_text(remove_mapping_entries(manifest.document.text(), path, &to_remove));
    let catalog = manifest.catalogs.default.as_mut().expect("catalog presence checked above");
    for pkg in &to_remove {
        catalog.shift_remove(pkg);
    }
    true
}

fn clear_default_catalog(manifest: &mut Manifest, path: &[&str]) -> bool {
    if let [block, key] = path {
        let changed = super::nested::set_nested_entry(
            manifest,
            &[*block],
            key,
            ("{}", &serde_json::json!({})),
        );
        manifest.catalogs.default = Some(IndexMap::new());
        return changed;
    }
    manifest.document.set_text(remove_top_level_block(manifest.document.text(), "catalog"));
    manifest.catalogs.default = None;
    manifest.document.keys.retain(|key| key != "catalog");
    true
}

fn remove_unused_named_catalogs(manifest: &mut Manifest, references: &CatalogReferences) -> bool {
    const BLOCK: &str = "catalogs";
    let Some(catalogs) = manifest.catalogs.named.as_ref() else { return false };

    let (names_to_drop, entry_removals) = unreferenced_catalog_entries(catalogs, references);

    let mut changed = false;
    for (name, to_remove) in &entry_removals {
        changed |= remove_catalog_entries(manifest, BLOCK, name, to_remove);
    }

    let total_names = manifest.catalogs.named.as_ref().map_or(0, IndexMap::len);
    if names_to_drop.len() == total_names {
        manifest.document.set_text(remove_top_level_block(manifest.document.text(), BLOCK));
        manifest.catalogs.named = None;
        manifest.document.keys.retain(|key| key != BLOCK);
        return true;
    }
    if !names_to_drop.is_empty() && has_removable_entries(manifest.document.text(), &[BLOCK]) {
        manifest.document.set_text(remove_mapping_entries(
            manifest.document.text(),
            &[BLOCK],
            &names_to_drop,
        ));
        let catalogs = manifest.catalogs.named.as_mut().expect("catalogs presence checked above");
        for name in &names_to_drop {
            catalogs.shift_remove(name);
        }
        changed = true;
    }
    changed
}

/// The named catalogs no project references at all, and the per-catalog
/// entries to drop from the ones still in use.
fn unreferenced_catalog_entries(
    catalogs: &IndexMap<String, IndexMap<String, String>>,
    references: &CatalogReferences,
) -> (Vec<String>, Vec<(String, Vec<String>)>) {
    let mut names_to_drop: Vec<String> = Vec::new();
    let mut entry_removals: Vec<(String, Vec<String>)> = Vec::new();
    for (name, entries) in catalogs {
        let to_remove: Vec<String> = entries
            .keys()
            .filter(|pkg| !is_referenced(references, pkg, &[name.as_str(), DEFAULT_CATALOG_NAME]))
            .cloned()
            .collect();
        if to_remove.len() == entries.len() {
            names_to_drop.push(name.clone());
        } else if !to_remove.is_empty() {
            entry_removals.push((name.clone(), to_remove));
        }
    }
    (names_to_drop, entry_removals)
}

fn remove_catalog_entries(
    manifest: &mut Manifest,
    block: &str,
    name: &str,
    to_remove: &[String],
) -> bool {
    if !has_removable_entries(manifest.document.text(), &[block, name]) {
        return false;
    }
    manifest.document.set_text(remove_mapping_entries(
        manifest.document.text(),
        &[block, name],
        to_remove,
    ));
    let entries = manifest.catalogs.named
        .as_mut()
        .and_then(|catalogs| catalogs.get_mut(name))
        .expect("named catalog presence checked above");
    for pkg in to_remove {
        entries.shift_remove(pkg);
    }
    true
}

/// Whether the mapping at `path` holds entries the removal splices can
/// excise: per-line entries in block style, or the entries of a
/// single-line flow mapping.
fn has_removable_entries(text: &str, path: &[&str]) -> bool {
    !mapping_keys(text, path).is_empty()
}
