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
    scanning::mapping_keys,
};
use crate::{
    model::{
        CatalogEntries,
        Manifest,
    },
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
            .then(|| Target::named(&manifest.catalogs, DEFAULT_CATALOG_NAME));
    }
    manifest.catalogs.named
        .as_ref()
        .is_some_and(|named| named.contains_key(catalog_name))
        .then(|| Target::named(&manifest.catalogs, catalog_name))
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

/// The `unused: prune` pass: drop the entries of each catalog with that
/// policy that no collected reference names. A default-catalog entry
/// survives via a reference to the default catalog; a named-catalog entry
/// survives via a reference to its catalog or to the default one. A catalog
/// with the policy keeps its packages under `entries`, so an emptied catalog
/// keeps its block, with `entries: {}`, and its policy. Returns whether
/// anything changed.
pub(crate) fn remove_unused_catalogs(
    manifest: &mut Manifest,
    references: &CatalogReferences,
) -> bool {
    let pruned: Vec<String> = manifest.catalogs.pruned
        .iter()
        .cloned()
        .collect();
    let mut changed = false;
    for name in &pruned {
        changed |= remove_unused_entries(manifest, references, name);
    }
    changed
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

fn remove_unused_entries(
    manifest: &mut Manifest,
    references: &CatalogReferences,
    name: &str,
) -> bool {
    let shorthand = name == DEFAULT_CATALOG_NAME && manifest.catalogs.default.is_some();
    let Some(entries) = catalog_entries(&mut manifest.catalogs, shorthand, name) else {
        return false;
    };
    let to_remove = unreferenced_entries(entries, references, name);
    if to_remove.is_empty() {
        return false;
    }
    let removes_all = to_remove.len() == entries.len();
    let block: &[&str] = if shorthand { &["catalog"] } else { &["catalogs", name] };
    let changed = if removes_all {
        empty_entries_at(manifest, block)
    } else {
        remove_entries_at(manifest, block, &to_remove)
    };
    if changed {
        forget_entries(&mut manifest.catalogs, shorthand, name, &to_remove);
    }
    changed
}

fn forget_entries(catalogs: &mut CatalogEntries, shorthand: bool, name: &str, removed: &[String]) {
    if let Some(entries) = catalog_entries(catalogs, shorthand, name) {
        for pkg in removed {
            entries.shift_remove(pkg);
        }
    }
}

/// The entries of the catalog `name` no collected reference names.
fn unreferenced_entries(
    entries: &IndexMap<String, String>,
    references: &CatalogReferences,
    name: &str,
) -> Vec<String> {
    let catalog_names: &[&str] = if name == DEFAULT_CATALOG_NAME {
        &[DEFAULT_CATALOG_NAME]
    } else {
        &[name, DEFAULT_CATALOG_NAME]
    };
    entries
        .keys()
        .filter(|pkg| !is_referenced(references, pkg, catalog_names))
        .cloned()
        .collect()
}

/// The `entries` path of the catalog at `block`, or `None` when the writer
/// cannot edit the catalog or its entries in place, such as an alias.
fn editable_entries_path<'a>(manifest: &Manifest, block: &[&'a str]) -> Option<Vec<&'a str>> {
    let path: Vec<&str> = block
        .iter()
        .copied()
        .chain(["entries"])
        .collect();
    let text = manifest.document.text();
    let unsupported = super::scanning::unsupported_nested_map(text, block)
        || super::scanning::unsupported_nested_map(text, &path);
    (!unsupported).then_some(path)
}

/// Set the `entries` of the catalog at `block` to `{}`.
fn empty_entries_at(manifest: &mut Manifest, block: &[&str]) -> bool {
    if editable_entries_path(manifest, block).is_none() {
        return false;
    }
    super::nested::set_nested_entry(manifest, block, "entries", ("{}", &serde_json::json!({})))
}

/// Remove `to_remove` from the `entries` of the catalog at `block`.
fn remove_entries_at(manifest: &mut Manifest, block: &[&str], to_remove: &[String]) -> bool {
    let Some(path) = editable_entries_path(manifest, block) else { return false };
    let text = manifest.document.text();
    if !has_removable_entries(text, &path) {
        return false;
    }
    manifest.document.set_text(remove_mapping_entries(text, &path, to_remove));
    true
}

fn catalog_entries<'a>(
    catalogs: &'a mut CatalogEntries,
    shorthand: bool,
    name: &str,
) -> Option<&'a mut IndexMap<String, String>> {
    if shorthand {
        catalogs.default.as_mut()
    } else {
        catalogs.named
            .as_mut()
            .and_then(|named| named.get_mut(name))
    }
}

/// Whether the mapping at `path` holds entries the removal splices can
/// excise: per-line entries in block style, or the entries of a
/// single-line flow mapping.
fn has_removable_entries(text: &str, path: &[&str]) -> bool {
    !mapping_keys(text, path).is_empty()
}
