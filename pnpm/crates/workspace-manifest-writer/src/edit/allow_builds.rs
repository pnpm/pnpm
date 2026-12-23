use super::{
    BatchReplaceMode,
    Inline,
    ManifestBatch,
    remove_top_level_block,
    scanning::{
        locate,
        locate_mapping,
        top_level_span,
    },
};
use crate::{
    flow,
    model::{
        AllowBuildValue,
        Manifest,
    },
};
use indexmap::IndexMap;
use std::collections::HashSet;

/// Upsert one `name → bool` entry into `batch`'s `allowBuilds:` block.
pub(crate) fn add_allow_build_in_batch(
    batch: &mut ManifestBatch,
    manifest: &mut Manifest,
    name: &str,
    value: bool,
) -> bool {
    const BLOCK: &str = "allowBuilds";
    let matches_existing = manifest.allow_builds
        .as_ref()
        .and_then(|builds| builds.get(name))
        == Some(&AllowBuildValue::Bool(value));
    if batch.top_mapping_contains(BLOCK, name) && matches_existing {
        return false;
    }
    let changed = batch
        .upsert_leaf(&[BLOCK], name, render_bool(value), BatchReplaceMode::ReplaceLine)
        .unwrap_or(false);
    manifest.allow_builds
        .get_or_insert_with(IndexMap::new)
        .insert(name.to_string(), AllowBuildValue::Bool(value));
    changed
}

/// Add `name: placeholder` into `batch`'s `allowBuilds:` block when absent.
pub(crate) fn add_undecided_allow_build_in_batch(
    batch: &mut ManifestBatch,
    manifest: &mut Manifest,
    name: &str,
    placeholder: &str,
    rendered_placeholder: &str,
) -> bool {
    const BLOCK: &str = "allowBuilds";
    let changed = batch
        .upsert_leaf(&[BLOCK], name, rendered_placeholder, BatchReplaceMode::SkipIfPresent)
        .unwrap_or(false);
    if changed {
        manifest.allow_builds
            .get_or_insert_with(IndexMap::new)
            .insert(name.to_string(), AllowBuildValue::String(placeholder.to_string()));
    }
    changed
}

pub(super) fn render_bool(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

/// Drop every entry whose package is provably absent from `resolved`,
/// decided entries and undecided placeholders alike. Keys with no
/// provable package name and entries for still-resolved packages always
/// stay. Returns the decided entries around the prune, or `None` when
/// nothing changed.
pub(crate) fn prune_allow_builds(
    manifest: &mut Manifest,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> Option<crate::PrunedAllowBuilds> {
    const BLOCK: &str = "allowBuilds";
    let allow_builds = manifest.allow_builds.as_ref()?;
    let prunable = prunable_allow_build_keys(allow_builds, resolved);
    if prunable.is_empty() {
        return None;
    }
    let before = decided_allow_builds(allow_builds);

    // The decoded map came from this same text, so an empty key list means
    // the narrow re-parse failed; without it surviving entries can't be
    // told apart from prunable ones, so the block must stay untouched.
    let all_keys = allow_builds_keys_in_text(manifest.document.text());
    if all_keys.is_empty() {
        return None;
    }

    if all_keys
        .iter()
        .all(|key| prunable.contains(key))
    {
        // The keys above came from a decode, but the block span is located
        // by raw key text: an escaped key such as "allow\u0042uilds" parses
        // fine yet has no span, and reporting a prune the document does
        // not show would desync the recorded workspace state from the
        // file.
        top_level_span(manifest.document.text(), BLOCK)?;
        manifest.document.set_text(remove_top_level_block(manifest.document.text(), BLOCK));
        manifest.allow_builds = None;
        manifest.document.keys.retain(|key| key != BLOCK);
        return Some(crate::PrunedAllowBuilds { before, after: None });
    }

    let new_text =
        text_without_allow_builds(manifest.document.text(), BLOCK, &prunable, &all_keys)?;
    if let Some(builds) = manifest.allow_builds.as_mut() {
        for key in &prunable {
            builds.shift_remove(key);
        }
    }
    manifest.document.set_text(new_text);
    let after = decided_allow_builds(manifest.allow_builds.as_ref().expect("the block survives"));
    Some(crate::PrunedAllowBuilds { before, after: (!after.is_empty()).then_some(after) })
}

/// The block's decided entries as a no-change prune report: a
/// permissions-only prune still moves the recorded `allowBuilds`, and the
/// patch needs the surviving block decisions to keep entries a pruned
/// permission merely shadowed.
pub(crate) fn current_allow_builds(manifest: &Manifest) -> crate::PrunedAllowBuilds {
    let decided = manifest.allow_builds
        .as_ref()
        .map(decided_allow_builds)
        .unwrap_or_default();
    crate::PrunedAllowBuilds {
        after: (!decided.is_empty()).then_some(decided.clone()),
        before: decided,
    }
}

/// The decided entries of an `allowBuilds` map, name → decision.
fn decided_allow_builds(
    allow_builds: &IndexMap<String, AllowBuildValue>,
) -> std::collections::BTreeMap<String, bool> {
    allow_builds
        .iter()
        .filter_map(|(key, value)| match value {
            AllowBuildValue::Bool(allowed) => Some((key.clone(), *allowed)),
            _ => None,
        })
        .collect()
}

/// The entries whose package the workspace no longer resolves. A value
/// that is neither a decision nor the undecided placeholder (a version
/// spec) is not pnpm's to drop.
fn prunable_allow_build_keys(
    allow_builds: &IndexMap<String, AllowBuildValue>,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> HashSet<String> {
    allow_builds
        .iter()
        .filter_map(|(key, value)| {
            let prunable_value = match value {
                AllowBuildValue::Bool(_) => true,
                AllowBuildValue::String(val) => val == crate::UNDECIDED_ALLOW_BUILD,
                AllowBuildValue::Other(_) => false,
            };
            if !prunable_value {
                return None;
            }
            let name = allow_build_key_package_name(key)?;
            (!resolved.contains_key(name)).then(|| key.clone())
        })
        .collect()
}

/// The document with the prunable entries removed, or `None` when the text
/// and the decoded map disagree and the block has to stay untouched.
fn text_without_allow_builds(
    text: &str,
    block: &str,
    prunable: &HashSet<String>,
    all_keys: &[String],
) -> Option<String> {
    let entries = match locate_mapping(text, &[block]) {
        Inline::Flow(collection) => {
            let prunable: Vec<String> = prunable.iter().cloned().collect();
            return Some(flow::remove_keys(text, &collection, &prunable));
        }
        Inline::Unsupported => return None,
        Inline::Block => locate(text, &[block]).map(|mapping| mapping.entries)?,
    };
    // Entries are removed by pairing each text line with its decoded key,
    // the raw key text can differ from the decoded form (quoting, escapes).
    // A count mismatch means the two views disagree (e.g. duplicate keys),
    // so leave the block untouched.
    if entries.is_empty() || entries.len() != all_keys.len() {
        return None;
    }
    let mut out = text.to_string();
    for (entry, key) in entries.iter().zip(all_keys).rev() {
        if prunable.contains(key) {
            out.replace_range(entry.removal.clone(), "");
        }
    }
    Some(out)
}

/// The name an `allowBuilds` key is looked up by in the resolved package
/// versions: the key itself for a bare name or a `crate:<name>` key (the
/// crate is recorded under the whole key), the name half of a
/// `name@version` dep-path key, or `None` for keys carrying no provable
/// package name (hashless git-repo keys, malformed shapes). The key
/// shapes mirror `allow_build_key_from_ignored_build` in the
/// deps-restorer crate, which this crate cannot depend on.
#[must_use]
pub fn allow_build_key_package_name(key: &str) -> Option<&str> {
    if let Some(name) = key.strip_prefix("crate:") {
        return pnpm_tool_protocol::is_crate_name(name).then_some(key);
    }
    if !key.contains('#') && (key.starts_with("git+") || key.contains("@git+")) {
        return None;
    }
    let name = match pnpm_deps_path::version_separator_index(key) {
        // The version part after the `@` separator must be non-empty.
        Some(at) if at + 1 < key.len() => &key[..at],
        Some(_) => return None,
        None => key,
    };
    (!name.is_empty() && !name.contains(':')).then_some(name)
}

fn allow_builds_keys_in_text(text: &str) -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct OnlyAllowBuilds {
        #[serde(default, rename = "allowBuilds")]
        allow_builds: Option<IndexMap<String, serde::de::IgnoredAny>>,
    }
    serde_saphyr::from_str::<OnlyAllowBuilds>(text)
        .ok()
        .and_then(|parsed| parsed.allow_builds)
        .map(IndexMap::into_keys)
        .map(std::iter::Iterator::collect)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
