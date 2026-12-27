use super::{
    Inline,
    insert_top_level_block,
    remove_mapping_entries,
    remove_top_level_block,
    replace_top_level_block,
    scanning::{
        locate,
        locate_mapping,
        locate_sequence,
        mapping_keys,
        top_level_span,
    },
    sequences::{
        detect_sequence_indent,
        reconcile_sequence_items,
        render_top_level_sequence,
        upsert_sequence_entry,
    },
};
use crate::{
    flow,
    model::{
        Manifest,
        SecurityExceptions,
    },
    render,
};

/// Set the ignore list to `ghsas` (the complete desired list) in whichever
/// spelling the manifest uses, the canonical `audit.ignore` wins over the
/// deprecated `auditConfig.ignoreGhsas`, matching the reader's precedence,
/// so a stale canonical list can't shadow the update on the next read. When
/// both spellings are present, the shadowed deprecated list is removed as
/// part of the write. `audit.ignore` is created when neither is present,
/// since pnpm 13 does not read `auditConfig`. An empty `ghsas` removes the
/// list, dropping its block when nothing else remains in it. Returns whether
/// anything changed.
pub(crate) fn set_audit_ignore_ghsas(manifest: &mut Manifest, ghsas: &[String]) -> bool {
    if manifest.exceptions.audit.is_some()
        || manifest.exceptions.legacy_audit_ghsas.is_none()
    {
        return set_audit_ignore(manifest, ghsas);
    }

    const BLOCK: &str = "auditConfig";
    if ghsas.is_empty() {
        return remove_audit_config_ghsas(manifest, BLOCK);
    }
    if manifest.exceptions.legacy_audit_ghsas.as_deref().unwrap_or_default() == ghsas {
        return false;
    }

    let new_text = upsert_sequence_entry(manifest.document.text(), BLOCK, "ignoreGhsas", ghsas);
    manifest.document.set_text(new_text);
    manifest.exceptions.legacy_audit_ghsas = Some(ghsas.to_vec());
    true
}

/// A manifest already using `audit.ignore` keeps using it, and drops the
/// legacy `auditConfig.ignoreGhsas` it also carries.
fn set_audit_ignore(manifest: &mut Manifest, ghsas: &[String]) -> bool {
    let mut changed = if ghsas.is_empty() {
        let had_list = manifest.exceptions.audit.take().is_some();
        remove_block_list_key(manifest, "audit", "ignore");
        had_list
    } else if manifest.exceptions.audit.as_deref() == Some(ghsas) {
        false
    } else {
        write_audit_ignore(manifest, ghsas);
        manifest.exceptions.audit = Some(ghsas.to_vec());
        true
    };
    if manifest.exceptions.legacy_audit_ghsas.is_some() {
        remove_block_list_key(manifest, "auditConfig", "ignoreGhsas");
        manifest.exceptions.legacy_audit_ghsas = None;
        changed = true;
    }
    changed
}

/// Write `audit.ignore` into the `audit` block, creating the block when the
/// manifest has none.
fn write_audit_ignore(manifest: &mut Manifest, ghsas: &[String]) {
    const BLOCK: &str = "audit";
    let text = manifest.document.text();
    if locate(text, &[BLOCK]).is_some() || matches!(locate_mapping(text, &[BLOCK]), Inline::Flow(_))
    {
        let new_text = upsert_sequence_entry(text, BLOCK, "ignore", ghsas);
        manifest.document.set_text(new_text);
        return;
    }
    let block = render_audit_block(ghsas);
    let new_text = insert_top_level_block(manifest, BLOCK, &block);
    manifest.document.set_text(new_text);
    manifest.document.keys = render::target_order(&manifest.document.keys, &[BLOCK.to_string()]);
}

fn remove_audit_config_ghsas(manifest: &mut Manifest, block: &str) -> bool {
    let text = manifest.document.text();
    // Nothing to remove if `ignoreGhsas` isn't present, and crucially,
    // don't touch sibling `auditConfig` keys.
    if locate(text, &[block]).is_none()
        || !mapping_keys(text, &[block])
            .iter()
            .any(|key| key == "ignoreGhsas")
    {
        return false;
    }
    remove_block_list_key(manifest, block, "ignoreGhsas");
    manifest.exceptions.legacy_audit_ghsas = None;
    true
}

/// Remove `block.key` from the document, the whole `block:` when the key is
/// its only entry, so no empty mapping is left behind. Sibling keys of
/// `block` are never touched. A missing block or key is a no-op.
fn remove_block_list_key(manifest: &mut Manifest, block: &str, key: &str) {
    let text = manifest.document.text();
    let keys = mapping_keys(text, &[block]);
    if !keys.iter().any(|k| k == key) {
        return;
    }
    if keys.iter().all(|k| k == key) {
        let new_text = remove_top_level_block(text, block);
        manifest.document.set_text(new_text);
        manifest.document.keys.retain(|k| k != block);
    } else {
        let new_text = remove_mapping_entries(text, &[block], &[key.to_string()]);
        manifest.document.set_text(new_text);
    }
}

/// An exclusion list and the setting that owns it.
#[derive(Clone, Copy)]
struct ExcludeList {
    /// The `pnpm-workspace.yaml` key holding the list.
    key: &'static str,
    section: fn(&SecurityExceptions) -> Option<&'static str>,
    decoded: fn(&mut SecurityExceptions) -> &mut Option<Vec<String>>,
}

const MINIMUM_RELEASE_AGE_EXCLUDE: ExcludeList = ExcludeList {
    key: "minimumReleaseAgeExclude",
    section: |exceptions| exceptions.nested_age.then_some("agePolicy"),
    decoded: |exceptions| &mut exceptions.release_age,
};

const TRUST_POLICY_EXCLUDE: ExcludeList = ExcludeList {
    key: "trustPolicyExclude",
    section: |exceptions| exceptions.nested_trust.then_some("trustPolicy"),
    decoded: |exceptions| &mut exceptions.trust_policy,
};

/// Replace the full release age exclusion list. The caller merges existing entries.
pub(crate) fn set_minimum_release_age_excludes(manifest: &mut Manifest, items: &[String]) -> bool {
    set_exclude_list(manifest, MINIMUM_RELEASE_AGE_EXCLUDE, items)
}

/// Reconcile a list in place to keep the comments on surviving entries.
fn set_exclude_list(manifest: &mut Manifest, list: ExcludeList, items: &[String]) -> bool {
    if let Some(section) = (list.section)(&manifest.exceptions) {
        let entries = (list.decoded)(&mut manifest.exceptions);
        let text = manifest.document.text();
        let Some(updated) =
            set_nested_excludes(text, section, entries.as_deref().unwrap_or_default(), items)
        else {
            return false;
        };
        manifest.document.set_text(updated);
        *entries = Some(items.to_vec());
        return true;
    }
    let ExcludeList { key: block, decoded, .. } = list;

    if items.is_empty() {
        return remove_exclude_list(manifest, list);
    }

    let current = decoded(&mut manifest.exceptions).as_deref().unwrap_or_default();
    if current == items {
        return false;
    }

    let text = manifest.document.text();
    match locate_sequence(text, &[block]) {
        Inline::Flow(collection) => {
            let rendered: Vec<String> = items
                .iter()
                .map(|item| render::render_value(item))
                .collect();
            manifest.document.set_text(flow::set_items(text.to_owned(), &collection, &rendered));
        }
        // Rendering the whole block afresh would drop the comments an
        // inline value this writer cannot edit may hold, so leave it be;
        // the public writer refuses such a manifest outright.
        Inline::Unsupported => return false,
        Inline::Block => {
            if let Some(new_text) = reconcile_sequence_items(text, block, current, items) {
                manifest.document.set_text(new_text);
            } else {
                replace_exclude_sequence(manifest, block, items);
            }
        }
    }
    *decoded(&mut manifest.exceptions) = Some(items.to_vec());
    true
}

fn set_nested_excludes(
    text: &str,
    section: &str,
    current: &[String],
    items: &[String],
) -> Option<String> {
    if current == items
        || matches!(locate_mapping(text, &[section]), Inline::Unsupported)
        || matches!(locate_sequence(text, &[section, "exclude"]), Inline::Unsupported)
    {
        return None;
    }
    // An empty list keeps legacy exclusions in other workspace files inactive.
    let updated = if items.is_empty() {
        upsert_sequence_entry(text, section, "exclude", items)
    } else {
        reconcile_nested_excludes(text, section, current, items)
            .unwrap_or_else(|| upsert_sequence_entry(text, section, "exclude", items))
    };
    Some(updated)
}

fn reconcile_nested_excludes(
    text: &str,
    section: &str,
    current: &[String],
    items: &[String],
) -> Option<String> {
    let mapping = locate(text, &[section])?;
    let entry = mapping.entries
        .iter()
        .find(|entry| entry.key == "exclude")?;
    let range = entry.line_start + mapping.entry_indent..entry.block_end;
    let updated = reconcile_sequence_items(&text[range.clone()], "exclude", current, items)?;
    let mut result = text.to_owned();
    result.replace_range(range, &updated);
    Some(result)
}

fn replace_exclude_sequence(manifest: &mut Manifest, block: &str, items: &[String]) {
    let indent = detect_sequence_indent(manifest.document.text(), block);
    let rendered = render_top_level_sequence(block, items, indent);
    if let Some(span) = top_level_span(manifest.document.text(), block) {
        manifest.document.set_text(replace_top_level_block(
            manifest.document.text(),
            &span,
            &rendered,
        ));
    } else {
        let new_text = insert_top_level_block(manifest, block, &rendered);
        manifest.document.set_text(new_text);
        manifest.document.keys =
            render::target_order(&manifest.document.keys, &[block.to_string()]);
    }
}

fn remove_exclude_list(manifest: &mut Manifest, list: ExcludeList) -> bool {
    let ExcludeList { key: block, decoded, .. } = list;
    let has_block = manifest.document.keys
        .iter()
        .any(|key| key == block);
    if !has_block {
        return false;
    }
    manifest.document.set_text(remove_top_level_block(manifest.document.text(), block));
    *decoded(&mut manifest.exceptions) = None;
    manifest.document.keys.retain(|key| key != block);
    true
}

/// The `minimumReleaseAgeExcludePrune` pass over `minimumReleaseAgeExclude:`.
/// Returns the changed list.
pub(crate) fn prune_minimum_release_age_excludes(
    manifest: &mut Manifest,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> Option<crate::PrunedList> {
    prune_exclude_list(manifest, MINIMUM_RELEASE_AGE_EXCLUDE, resolved)
}

/// The `trustPolicyExcludePrune` pass over `trustPolicyExclude:`. Returns
/// whether anything changed.
pub(crate) fn prune_trust_policy_excludes(
    manifest: &mut Manifest,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> Result<Option<crate::PrunedList>, Box<yamlpatch::Error>> {
    if !manifest.exceptions.nested_trust || manifest.exceptions.trust_policy.is_none() {
        return Ok(prune_exclude_list(manifest, TRUST_POLICY_EXCLUDE, resolved));
    }
    let text = manifest.document.text();
    let paths: &[&[&str]] = &[&["trustPolicy"], &["trustPolicy", "exclude"]];
    if crate::unsupported_inline_key(text, paths).is_none() {
        return Ok(prune_exclude_list(manifest, TRUST_POLICY_EXCLUDE, resolved));
    }
    // The line editor cannot splice a flow collection across multiple lines.
    let before = manifest.exceptions.trust_policy.as_deref().unwrap_or_default();
    let after =
        pnpm_config::version_policy::drop_unresolved_package_version_specs(before, resolved);
    if before == after {
        return Ok(None);
    }
    let original = pnpm_yaml_document_sync::parse(text)?;
    let mut updated = original.clone();
    updated["trustPolicy"]["exclude"] = serde_json::json!(after);
    manifest.document.set_text(pnpm_yaml_document_sync::sync_parsed(text, &original, &updated)?);
    let before = manifest.exceptions.trust_policy.replace(after.clone()).unwrap_or_default();
    Ok(Some(crate::PrunedList { before, after: Some(after) }))
}

/// Prune `list`'s entries against the versions the freshly resolved lockfile
/// records. The per-entry decision lives in
/// [`pnpm_config::version_policy::drop_unresolved_package_version_specs`]; the
/// write goes through [`set_exclude_list`]'s entry-by-entry reconciliation, so
/// the comments of the surviving entries stay, a pruned-to-empty list drops
/// the block, and an unchanged list is a no-op. A list that is absent or
/// already empty is left verbatim; it has nothing to prune, and dropping the
/// block would diverge from pnpm. Returns the changed list.
fn prune_exclude_list(
    manifest: &mut Manifest,
    list: ExcludeList,
    resolved: &pnpm_config::version_policy::ResolvedPackageVersions,
) -> Option<crate::PrunedList> {
    let current = (list.decoded)(&mut manifest.exceptions).as_deref().unwrap_or_default();
    if current.is_empty() {
        return None;
    }
    let pruned =
        pnpm_config::version_policy::drop_unresolved_package_version_specs(current, resolved);
    if pruned == current {
        return None;
    }
    let before = current.to_vec();
    let retain_list = !pruned.is_empty() || (list.section)(&manifest.exceptions).is_some();
    set_exclude_list(manifest, list, &pruned)
        .then(|| crate::PrunedList { before, after: retain_list.then_some(pruned) })
}

/// Render a brand-new `auditConfig:` block holding `ignoreGhsas`. GHSA IDs are
/// plain scalars, but route through [`render::render_value`] for safety.
fn render_audit_block(ghsas: &[String]) -> String {
    let mut block = String::from("audit:\n  ignore:\n");
    for ghsa in ghsas {
        block.push_str("    - ");
        block.push_str(&render::render_value(ghsa));
        block.push('\n');
    }
    block
}
