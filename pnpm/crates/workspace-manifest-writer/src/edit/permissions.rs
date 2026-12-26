use super::{
    Inline,
    ManifestBatch,
    allow_builds::render_bool,
    remove_top_level_block,
    scanning::{
        locate,
        locate_mapping,
        top_level_span,
    },
};
use crate::{
    build_settings::PermissionValue,
    flow,
    model::Manifest,
    render,
};
use indexmap::IndexMap;
use pnpm_config::{
    PackagePermissions,
    SkillsPermission,
};
use std::collections::HashSet;

/// Upsert `permissions.<pkg>.<capability>: <value>` in `batch`.
pub(crate) fn set_permission_in_batch(
    batch: &mut ManifestBatch,
    manifest: &Manifest,
    pkg: &str,
    capability: &str,
    value: &PermissionValue,
) -> bool {
    let mut path = manifest.document.sections.permissions().to_vec();
    path.push(pkg);
    batch.set_nested_entry(
        &path,
        capability,
        &render_permission_value(value),
        &permission_json(value),
    )
}

/// Add `permissions.<pkg>.<capability>: <rendered_placeholder>` in `batch` when absent.
pub(crate) fn scaffold_permission_in_batch(
    batch: &mut ManifestBatch,
    manifest: &Manifest,
    pkg: &str,
    capability: &str,
    placeholder_json: &serde_json::Value,
    rendered_placeholder: &str,
) -> bool {
    let mut path = manifest.document.sections.permissions().to_vec();
    path.push(pkg);
    batch.set_nested_entry_if_absent(&path, capability, rendered_placeholder, placeholder_json)
}

/// Filter `names` to those not already present in `allowBuilds` or `permissions.<name>.build`.
pub(crate) fn unrecorded_scaffold_names<'a>(
    manifest: &Manifest,
    names: Vec<&'a str>,
) -> Vec<&'a str> {
    if names.is_empty() {
        return names;
    }
    let doc: Option<serde_json::Value> = serde_saphyr::from_str(manifest.document.text()).ok();
    let perms_path = manifest.document.sections.permissions();
    names
        .into_iter()
        .filter(|&name| {
            if manifest.allow_builds
                .as_ref()
                .is_some_and(|builds| builds.contains_key(name))
            {
                return false;
            }
            let has_build = doc
                .as_ref()
                .is_some_and(|root| {
                    perms_path
                        .iter()
                        .chain([&name, &"build"])
                        .try_fold(root, |value, seg| value.get(seg))
                        .is_some()
                });
            !has_build
        })
        .collect()
}

/// Upsert `globalPackagesConfig.permissions.<pkg>.<capability>: <value>` in `batch`.
pub(crate) fn set_global_packages_permission_in_batch(
    batch: &mut ManifestBatch,
    manifest: &Manifest,
    pkg: &str,
    capability: &str,
    value: &PermissionValue,
) -> bool {
    let mut path = manifest.document.sections.global_permissions().to_vec();
    path.push(pkg);
    batch.set_nested_entry(
        &path,
        capability,
        &render_permission_value(value),
        &permission_json(value),
    )
}

/// Remove `pkg`'s entry from `allowBuilds:` in `batch`, dropping the block when empty.
pub(crate) fn remove_allow_build_in_batch(
    batch: &mut ManifestBatch,
    manifest: &mut Manifest,
    pkg: &str,
) -> bool {
    const ALLOW_BUILDS: &str = "allowBuilds";
    let Some(allow_builds) = manifest.allow_builds.as_mut() else { return false };
    if allow_builds.shift_remove(pkg).is_none() {
        return false;
    }
    if allow_builds.is_empty() {
        manifest.allow_builds = None;
        manifest.document.keys.retain(|key| key != ALLOW_BUILDS);
        batch.remove_whole_top_block(ALLOW_BUILDS);
        return true;
    }
    batch.remove_from_top_block(ALLOW_BUILDS, pkg)
}

/// The entry's value text: booleans plain, a chosen skills list inline in
/// flow style (`skills: [guide, migrate]`), one line per entry, so every
/// splice above stays line-based.
fn render_permission_value(value: &PermissionValue) -> String {
    match value {
        PermissionValue::Build(allowed) => render_bool(*allowed).to_string(),
        PermissionValue::Skills(SkillsPermission::All(allowed)) => {
            render_bool(*allowed).to_string()
        }
        PermissionValue::Skills(SkillsPermission::Chosen(chosen)) => {
            format!(
                "[{}]",
                chosen
                    .iter()
                    .map(|skill| render_flow_item(skill))
                    .collect::<Vec<String>>()
                    .join(", "),
            )
        }
    }
}

/// `item` rendered for a flow sequence. A plain scalar there ends at a flow
/// indicator, and a skill name is a directory name a package chose, so one
/// holding an indicator is double-quoted.
fn render_flow_item(item: &str) -> String {
    if item.contains([',', '[', ']', '{', '}']) {
        serde_json::to_string(item).expect("serializing a string to JSON never fails")
    } else {
        render::render_value(item)
    }
}

/// The value as JSON, compared against what the document records for the
/// no-op decision.
fn permission_json(value: &PermissionValue) -> serde_json::Value {
    serde_json::to_value(value).expect("a permission value serializes to JSON")
}

/// Drop the `permissions` entries whose package is provably absent from
/// `resolved`. Keys with no provable package name and entries for
/// still-resolved packages always stay. Returns the pruned entries'
/// decided capabilities, or `None` when nothing changed.
pub(crate) fn prune_permissions(
    manifest: &mut Manifest,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> Option<crate::PrunedPermissions> {
    const BLOCK: &str = "permissions";
    let rules = manifest.permissions_rules.as_ref()?;
    let prunable = prunable_permission_keys(rules, resolved);
    if prunable.is_empty() {
        return None;
    }
    let pruned = crate::PrunedPermissions::of(rules, &prunable);

    let path = manifest.document.sections.permissions();
    if rules.len() == prunable.len() {
        // The block span is located by raw key text: an escaped key parses
        // fine yet has no span, and reporting a prune the document does
        // not show would desync the recorded workspace state from the
        // file.
        top_level_span(manifest.document.text(), BLOCK)?;
        // A section keeps its `unused` policy for future installs, so only
        // its rules empty out. The rewrite refuses a section whose text
        // the scanner cannot edit: an inline shape (a multi-line flow
        // `permissions: {`) would gain a second top-level block instead,
        // and an escaped `rules` key would be duplicated beside its
        // undecoded twin.
        if path.len() > 1 {
            let text = manifest.document.text();
            if super::scanning::unsupported_nested_map(text, path)
                || (matches!(locate_mapping(text, path), Inline::Block)
                    && locate(text, path).is_none())
            {
                return None;
            }
            let empty = serde_json::json!({});
            super::nested::set_nested_entry(manifest, &[BLOCK], "rules", ("{}", &empty));
            manifest.permissions_rules = Some(IndexMap::new());
            return Some(pruned);
        }
        manifest.document.set_text(remove_top_level_block(manifest.document.text(), BLOCK));
        manifest.permissions_rules = None;
        manifest.document.keys.retain(|key| key != BLOCK);
        return Some(pruned);
    }

    let new_text = text_without_permissions(manifest.document.text(), path, &prunable, rules)?;
    let rules = manifest.permissions_rules.as_mut().expect("some entries survive");
    for key in &prunable {
        rules.shift_remove(key);
    }
    manifest.document.set_text(new_text);
    Some(pruned)
}

/// The `permissions` keys whose package is provably absent from
/// `resolved`.
fn prunable_permission_keys(
    rules: &IndexMap<String, PackagePermissions>,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> HashSet<String> {
    rules
        .keys()
        .filter_map(|key| {
            let name = super::allow_build_key_package_name(key)?;
            (!resolved.contains_key(name)).then(|| key.clone())
        })
        .collect()
}

/// The document with the prunable `permissions` entries removed, or `None`
/// when the text and the decoded map disagree and the block has to stay
/// untouched.
fn text_without_permissions(
    text: &str,
    path: &[&str],
    prunable: &HashSet<String>,
    rules: &IndexMap<String, PackagePermissions>,
) -> Option<String> {
    let entries = match locate_mapping(text, path) {
        Inline::Flow(collection) => {
            let prunable: Vec<String> = prunable.iter().cloned().collect();
            return Some(flow::remove_keys(text, &collection, &prunable));
        }
        Inline::Unsupported => return None,
        Inline::Block => locate(text, path).map(|mapping| mapping.entries)?,
    };
    // Pair the spans with the decoded keys by name: the decoded map
    // orders a package named `rules` or `unused` after the others while
    // the spans stay in document order. A count mismatch (duplicate
    // keys) or a key the decoded map does not hold (an escaped one, raw
    // in the text) leaves the block untouched.
    if entries.len() != rules.len() {
        return None;
    }
    let mut removals = Vec::new();
    for entry in entries {
        if !rules.contains_key(&entry.key) {
            return None;
        }
        if prunable.contains(&entry.key) {
            removals.push(entry.removal);
        }
    }
    let mut out = text.to_string();
    for span in removals.into_iter().rev() {
        out.replace_range(span, "");
    }
    Some(out)
}
