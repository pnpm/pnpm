use super::{
    AllowBuildValue,
    HashSet,
    IndexMap,
    Inline,
    Manifest,
    flow,
    locate,
    locate_mapping,
    remove_top_level_block,
};

pub(super) fn render_bool(value: bool) -> &'static str {
    if value { "true" } else { "false" }
}

/// Drop undecided placeholder entries in `allowBuilds` or
/// `permissions.<pkg>.build` whose package is provably absent from `resolved`.
/// Explicit decisions, keys with no provable package name, and entries for
/// still-resolved packages always stay.
pub(crate) fn prune_allow_builds(
    manifest: &mut Manifest,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> bool {
    prune_legacy_allow_builds(manifest, resolved) | prune_permission_builds(manifest, resolved)
}

fn prune_legacy_allow_builds(
    manifest: &mut Manifest,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> bool {
    const BLOCK: &str = "allowBuilds";
    let Some(allow_builds) = manifest.allow_builds.as_ref() else {
        return false;
    };
    let prunable = prunable_allow_build_keys(allow_builds, resolved);
    if prunable.is_empty() {
        return false;
    }

    // The decoded map came from this same text, so an empty key list means
    // the narrow re-parse failed; without it surviving entries can't be
    // told apart from prunable ones, so the block must stay untouched.
    let all_keys = allow_builds_keys_in_text(manifest.document.text());
    if all_keys.is_empty() {
        return false;
    }

    if all_keys
        .iter()
        .all(|key| prunable.contains(key))
    {
        manifest.document.set_text(remove_top_level_block(manifest.document.text(), BLOCK));
        manifest.allow_builds = None;
        manifest.document.keys.retain(|key| key != BLOCK);
        return true;
    }

    let Some(new_text) =
        text_without_allow_builds(manifest.document.text(), BLOCK, &prunable, &all_keys)
    else {
        return false;
    };
    if let Some(builds) = manifest.allow_builds.as_mut() {
        for key in &prunable {
            builds.shift_remove(key);
        }
    }
    manifest.document.set_text(new_text);
    true
}

/// The undecided entries whose package the workspace no longer resolves. A
/// decided entry is the user's answer and always stays.
fn prunable_allow_build_keys(
    allow_builds: &IndexMap<String, AllowBuildValue>,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> HashSet<String> {
    allow_builds
        .iter()
        .filter_map(|(key, value)| {
            let AllowBuildValue::String(val) = value else {
                return None;
            };
            if val != crate::UNDECIDED_ALLOW_BUILD {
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
            out.replace_range(entry.line_start..entry.block_end, "");
        }
    }
    Some(out)
}

/// The package name an `allowBuilds` key identifies (the key itself for a
/// bare name, the name half of a `name@version` dep-path key) or `None`
/// for keys carrying no single package name (hashless git-repo keys,
/// malformed shapes). The key shapes mirror
/// `allow_build_key_from_ignored_build` in the deps-restorer crate, which
/// this crate cannot depend on.
fn allow_build_key_package_name(key: &str) -> Option<&str> {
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

fn prune_permission_builds(
    manifest: &mut Manifest,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> bool {
    let perms_path = manifest.document.sections.permissions().to_vec();
    let Some(rules) = permissions_rules_in_text(manifest.document.text(), &perms_path) else {
        return false;
    };
    let prunable = prunable_permission_keys(&rules, resolved);
    if prunable.is_empty() {
        return false;
    }
    if perms_path == ["permissions"]
        && prunable.len() == rules.len()
        && prunable.values().all(|&whole_pkg| whole_pkg)
    {
        let new_text = remove_top_level_block(manifest.document.text(), "permissions");
        if serde_saphyr::from_str::<serde_json::Value>(&new_text).is_err() {
            return false;
        }
        manifest.document.set_text(new_text);
        manifest.document.keys.retain(|key| key != "permissions");
        return true;
    }
    if has_unsupported_inline_permission_block(manifest.document.text(), &perms_path, &prunable) {
        return false;
    }
    let Some(new_text) =
        text_without_permission_builds(manifest.document.text(), &perms_path, &rules, &prunable)
    else {
        return false;
    };
    if serde_saphyr::from_str::<serde_json::Value>(&new_text).is_err() {
        return false;
    }
    manifest.document.set_text(new_text);
    true
}

fn has_unsupported_inline_permission_block(
    text: &str,
    perms_path: &[&str],
    prunable: &std::collections::HashMap<String, bool>,
) -> bool {
    let mut blocks: Vec<Vec<&str>> = vec![perms_path.to_vec()];
    for pkg in prunable.keys() {
        let mut path = perms_path.to_vec();
        path.push(pkg.as_str());
        blocks.push(path);
    }
    let block_slices: Vec<&[&str]> = blocks
        .iter()
        .map(Vec::as_slice)
        .collect();
    super::first_unsupported_inline_key(text, &block_slices).is_some()
}

type PermissionRulesMap = IndexMap<String, IndexMap<String, serde_json::Value>>;

fn permissions_rules_in_text(text: &str, perms_path: &[&str]) -> Option<PermissionRulesMap> {
    let mut root: serde_json::Value = serde_saphyr::from_str(text).ok()?;
    for &seg in perms_path {
        root = root.as_object_mut()?.remove(seg)?;
    }
    serde_json::from_value(root).ok()
}

fn prunable_permission_keys(
    rules: &PermissionRulesMap,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> std::collections::HashMap<String, bool> {
    rules
        .iter()
        .filter_map(|(key, capabilities)| {
            let is_undecided = capabilities.get("build").and_then(serde_json::Value::as_str)
                == Some(crate::UNDECIDED_ALLOW_BUILD);
            if !is_undecided {
                return None;
            }
            let name = allow_build_key_package_name(key)?;
            (!resolved.contains_key(name)).then(|| (key.clone(), capabilities.len() == 1))
        })
        .collect()
}

fn text_without_permission_builds(
    text: &str,
    perms_path: &[&str],
    rules: &PermissionRulesMap,
    prunable: &std::collections::HashMap<String, bool>,
) -> Option<String> {
    let mapping = locate(text, perms_path)?;
    if mapping.entries.is_empty() || mapping.entries.len() != rules.len() {
        return None;
    }
    let mut ranges = Vec::new();
    for (entry, (pkg_key, capabilities)) in mapping.entries.iter().zip(rules.iter()) {
        let Some(&whole_pkg) = prunable.get(pkg_key) else {
            continue;
        };
        if whole_pkg {
            ranges.push(entry.removal.clone());
            continue;
        }
        let mut pkg_path = perms_path.to_vec();
        pkg_path.push(pkg_key);
        let pkg_mapping = locate(text, &pkg_path)?;
        if pkg_mapping.entries.len() != capabilities.len() {
            return None;
        }
        let (_, cap_entry) = capabilities
            .keys()
            .zip(pkg_mapping.entries.iter())
            .find(|(cap, _)| cap.as_str() == "build")?;
        ranges.push(cap_entry.removal.clone());
    }
    ranges.sort_by_key(|range| range.start);
    let mut out = text.to_string();
    for range in ranges.into_iter().rev() {
        out.replace_range(range, "");
    }
    Some(out)
}
