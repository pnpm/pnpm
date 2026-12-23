//! Format-preserving edits for `patchedDependencies:` (flat maps,
//! structured `rules:` + `unused:` sections, and detailed entries).

use indexmap::IndexMap;

use super::{
    BatchReplaceMode,
    ManifestBatch,
    nested,
    remove_mapping_entries,
    remove_top_level_block,
    upsert_top_level_entry,
};
use crate::{
    model::Manifest,
    render,
};

/// Whether committing a patch should keep or clear existing `fixes:` claims
/// on a detailed `patchedDependencies` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchFixClaimMode {
    Keep,
    Clear,
}

/// Upsert a single `patchedDependencies` entry, preserving existing
/// structured sections (`rules:`) and detailed entry metadata (`fixes:`, `unused:`).
pub(crate) fn upsert_patched_dependency(
    manifest: &mut Manifest,
    manifest_dir: Option<&std::path::Path>,
    selector: &str,
    patch: &str,
    fix_mode: PatchFixClaimMode,
) -> Result<bool, Box<yamlpatch::Error>> {
    let section_path = manifest.document.sections.patched_dependencies();
    if manifest.patched_dependencies.non_scalars.contains_key(selector) {
        return Ok(upsert_detailed_patched_dependency(
            manifest,
            manifest_dir,
            section_path,
            selector,
            patch,
            fix_mode,
        ));
    }
    let mut changed = upsert_scalar_patched_dependency(manifest, section_path, selector, patch)?;
    if matches!(fix_mode, PatchFixClaimMode::Clear) {
        changed |=
            clear_fixes_for_patch_path(manifest, manifest_dir, section_path, selector, patch);
    }
    Ok(changed)
}

fn upsert_scalar_patched_dependency(
    manifest: &mut Manifest,
    section_path: &[&str],
    selector: &str,
    patch: &str,
) -> Result<bool, Box<yamlpatch::Error>> {
    let current_matches = manifest.patched_dependencies.scalars
        .as_ref()
        .and_then(|deps| deps.get(selector))
        .map(String::as_str)
        == Some(patch);
    let changed = if section_path.len() > 1 {
        if current_matches {
            false
        } else {
            nested::set_nested_entry(
                manifest,
                section_path,
                selector,
                (&render::render_value(patch), &serde_json::Value::from(patch)),
            )
        }
    } else {
        upsert_top_level_entry(manifest, "patchedDependencies", selector, patch, current_matches)?
    };
    if changed {
        manifest.patched_dependencies.scalars
            .get_or_insert_with(IndexMap::new)
            .insert(selector.to_string(), patch.to_string());
    }
    Ok(changed)
}

/// Upsert `patchedDependencies:` entries into the workspace manifest,
/// creating the block when needed.
pub(crate) fn add_patched_dependencies(
    manifest: &mut Manifest,
    patched_dependencies: &IndexMap<String, String>,
) -> Result<bool, Box<yamlpatch::Error>> {
    let section_path = manifest.document.sections.patched_dependencies();

    if patched_dependencies.is_empty()
        && manifest.patched_dependencies.non_scalars.is_empty()
    {
        return Ok(clear_or_drop_patched_dependencies(manifest, section_path));
    }

    let mut changed = drop_omitted_patches(manifest, section_path, patched_dependencies);
    let mut batch = ManifestBatch::new(manifest);
    let mut fallbacks = Vec::new();
    for (key, path) in patched_dependencies {
        changed |=
            upsert_patched_in_batch(&mut batch, manifest, section_path, key, path, &mut fallbacks);
    }
    batch.finish(manifest, &fallbacks)?;
    if patched_dependencies.is_empty()
        && manifest.patched_dependencies.non_scalars.is_empty()
    {
        changed |= clear_or_drop_patched_dependencies(manifest, section_path);
    }
    Ok(changed)
}

fn upsert_patched_in_batch(
    batch: &mut ManifestBatch,
    manifest: &mut Manifest,
    section_path: &[&str],
    selector: &str,
    patch: &str,
    fallbacks: &mut Vec<(Vec<String>, String, String)>,
) -> bool {
    if manifest.patched_dependencies.non_scalars.contains_key(selector) {
        let mut entry_path = section_path.to_vec();
        entry_path.push(selector);
        return upsert_detailed_patched_in_batch(batch, manifest, &entry_path, selector, patch);
    }
    upsert_scalar_patched_in_batch(batch, manifest, section_path, selector, patch, fallbacks)
}

fn upsert_detailed_patched_in_batch(
    batch: &mut ManifestBatch,
    manifest: &mut Manifest,
    entry_path: &[&str],
    selector: &str,
    patch: &str,
) -> bool {
    if manifest.patched_dependencies.non_scalars.get(selector).map(String::as_str) == Some(patch) {
        return false;
    }
    manifest.patched_dependencies.non_scalars.insert(selector.to_string(), patch.to_string());
    batch.set_nested_entry(
        entry_path,
        "path",
        &render::render_value(patch),
        &serde_json::Value::from(patch),
    )
}

fn upsert_scalar_patched_in_batch(
    batch: &mut ManifestBatch,
    manifest: &mut Manifest,
    section_path: &[&str],
    selector: &str,
    patch: &str,
    fallbacks: &mut Vec<(Vec<String>, String, String)>,
) -> bool {
    let matches = manifest.patched_dependencies.scalars
        .as_ref()
        .and_then(|deps| deps.get(selector))
        .map(String::as_str)
        == Some(patch);
    if matches {
        return false;
    }
    let rendered = render::render_value(patch);
    let changed = if section_path.len() > 1 {
        batch.set_nested_entry(section_path, selector, &rendered, &serde_json::Value::from(patch))
    } else {
        let applied =
            batch.upsert_leaf(section_path, selector, &rendered, BatchReplaceMode::ReplaceScalar);
        if applied.is_none() {
            fallbacks.push((
                section_path
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
                selector.to_string(),
                patch.to_string(),
            ));
        }
        applied.unwrap_or(true)
    };
    if changed {
        manifest.patched_dependencies.scalars
            .get_or_insert_with(IndexMap::new)
            .insert(selector.to_string(), patch.to_string());
    }
    changed
}

fn clear_or_drop_patched_dependencies(manifest: &mut Manifest, section_path: &[&str]) -> bool {
    if section_path.len() > 1 {
        clear_structured_patch_rules(manifest, section_path)
    } else {
        drop_patched_dependencies(manifest, "patchedDependencies")
    }
}

fn clear_structured_patch_rules(manifest: &mut Manifest, section_path: &[&str]) -> bool {
    let Some((&rules_key, parent_path)) = section_path.split_last() else {
        return false;
    };
    let changed = nested::set_nested_entry(
        manifest,
        parent_path,
        rules_key,
        ("{}", &serde_json::Value::Object(serde_json::Map::new())),
    );
    manifest.patched_dependencies.scalars = None;
    changed
}

fn upsert_detailed_patched_dependency(
    manifest: &mut Manifest,
    manifest_dir: Option<&std::path::Path>,
    section_path: &[&str],
    selector: &str,
    patch: &str,
    fix_mode: PatchFixClaimMode,
) -> bool {
    let unchanged_path =
        manifest.patched_dependencies.non_scalars.get(selector).map(String::as_str) == Some(patch);
    if unchanged_path && matches!(fix_mode, PatchFixClaimMode::Keep) {
        return false;
    }
    let mut entry_path = section_path.to_vec();
    entry_path.push(selector);
    let mut changed = if unchanged_path {
        false
    } else {
        manifest.patched_dependencies.non_scalars.insert(selector.to_string(), patch.to_string());
        nested::set_nested_entry(
            manifest,
            &entry_path,
            "path",
            (&render::render_value(patch), &serde_json::Value::from(patch)),
        )
    };
    if matches!(fix_mode, PatchFixClaimMode::Clear) {
        changed |=
            clear_fixes_for_patch_path(manifest, manifest_dir, section_path, selector, patch);
    }
    changed
}

fn clear_fixes_for_patch_path(
    manifest: &mut Manifest,
    manifest_dir: Option<&std::path::Path>,
    section_path: &[&str],
    selector: &str,
    patch: &str,
) -> bool {
    let targets = matching_non_scalar_selectors(manifest, manifest_dir, selector, patch);
    let mut changed = false;
    for target in targets {
        let mut entry_path = section_path.to_vec();
        entry_path.push(&target);
        let before = manifest.document.text().to_string();
        let after = remove_mapping_entries(&before, &entry_path, &["fixes".to_string()]);
        if after != before {
            manifest.document.set_text(after);
            changed = true;
        }
    }
    changed
}

pub(crate) fn matching_non_scalar_selectors(
    manifest: &Manifest,
    manifest_dir: Option<&std::path::Path>,
    selector: &str,
    patch: &str,
) -> Vec<String> {
    let normalized = normalized_patch_path(patch);
    let dest_canon = canonical_patch_targets(manifest_dir, patch);
    manifest.patched_dependencies.non_scalars
        .iter()
        .filter(|(key, existing_path)| {
            *key == selector
                || normalized_patch_path(existing_path) == normalized
                || shares_canonical_target(manifest_dir, existing_path, &dest_canon)
        })
        .map(|(key, _)| key.clone())
        .collect()
}

fn shares_canonical_target(
    manifest_dir: Option<&std::path::Path>,
    existing_path: &str,
    dest_canon: &[std::path::PathBuf],
) -> bool {
    !dest_canon.is_empty()
        && canonical_patch_targets(manifest_dir, existing_path)
            .iter()
            .any(|candidate| dest_canon.contains(candidate))
}

fn canonical_patch_targets(
    manifest_dir: Option<&std::path::Path>,
    rel: &str,
) -> Vec<std::path::PathBuf> {
    let Some(dir) = manifest_dir else {
        return Vec::new();
    };
    let raw = dir.join(rel);
    let lexical = pnpm_fs::lexical_normalize(&raw);
    let slash_lexical = pnpm_fs::lexical_normalize(&dir.join(rel.replace('\\', "/")));
    [raw, lexical, slash_lexical]
        .into_iter()
        .map(std::fs::canonicalize)
        .filter_map(Result::ok)
        .collect()
}

pub(crate) fn normalized_patch_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    normalized
        .strip_prefix("./")
        .unwrap_or(&normalized)
        .to_string()
}

/// Drop the whole block, for a patch set that is now empty.
fn drop_patched_dependencies(manifest: &mut Manifest, block: &str) -> bool {
    let has_block = manifest.document.keys
        .iter()
        .any(|key| key == block);
    if manifest.patched_dependencies.scalars.is_none() && !has_block {
        return false;
    }
    manifest.document.set_text(remove_top_level_block(manifest.document.text(), block));
    manifest.patched_dependencies.scalars = None;
    manifest.document.keys.retain(|key| key != block);
    true
}

/// Drop the recorded patches the new set no longer names.
fn drop_omitted_patches(
    manifest: &mut Manifest,
    section_path: &[&str],
    patched_dependencies: &IndexMap<String, String>,
) -> bool {
    let scalar_omitted = manifest.patched_dependencies.scalars
        .iter()
        .flatten()
        .map(|(key, _)| key);
    let non_scalar_omitted = manifest.patched_dependencies.non_scalars.keys();
    let omitted: Vec<String> = scalar_omitted
        .chain(non_scalar_omitted)
        .filter(|key| !patched_dependencies.contains_key(*key))
        .cloned()
        .collect();
    if omitted.is_empty() {
        return false;
    }
    manifest.document.set_text(remove_mapping_entries(
        manifest.document.text(),
        section_path,
        &omitted,
    ));
    if let Some(current) = manifest.patched_dependencies.scalars.as_mut() {
        for key in &omitted {
            current.shift_remove(key);
        }
    }
    for key in &omitted {
        manifest.patched_dependencies.non_scalars.shift_remove(key);
    }
    true
}
