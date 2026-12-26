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
    model::Manifest,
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

/// A top-level exclude list of package/version specs.
#[derive(Clone, Copy)]
struct ExcludeList {
    /// The `pnpm-workspace.yaml` key holding the list.
    key: &'static str,
    /// The decoded copy [`Manifest`] keeps, read for no-op detection and
    /// kept in step with every text edit.
    decoded: fn(&mut Manifest) -> &mut Option<Vec<String>>,
}

const MINIMUM_RELEASE_AGE_EXCLUDE: ExcludeList = ExcludeList {
    key: "minimumReleaseAgeExclude",
    decoded: |manifest| &mut manifest.exceptions.release_age,
};

const TRUST_POLICY_EXCLUDE: ExcludeList = ExcludeList {
    key: "trustPolicyExclude",
    decoded: |manifest| &mut manifest.exceptions.trust_policy,
};

/// Set the top-level `minimumReleaseAgeExclude:` block to `items` (the
/// complete desired list), creating or replacing it, and removing it when
/// `items` is empty. The caller is responsible for merging with the existing
/// entries (via `pnpm_config::version_policy::merge_package_version_specs`)
/// before calling. Returns whether anything changed.
pub(crate) fn set_minimum_release_age_excludes(manifest: &mut Manifest, items: &[String]) -> bool {
    set_exclude_list(manifest, MINIMUM_RELEASE_AGE_EXCLUDE, items)
}

/// Set `list`'s top-level block to `items` (the complete desired list),
/// creating or replacing it, and removing it when `items` is empty. A
/// block-style list whose entries are already on disk is reconciled entry by
/// entry, an entry whose value survives keeps its lines, comments included,
/// and only the changed entries are re-rendered. Returns whether anything
/// changed.
fn set_exclude_list(manifest: &mut Manifest, list: ExcludeList, items: &[String]) -> bool {
    if list.key == MINIMUM_RELEASE_AGE_EXCLUDE.key && manifest.exceptions.nested_age {
        return set_nested_age_excludes(manifest, items);
    }
    let ExcludeList { key: block, decoded } = list;

    if items.is_empty() {
        return remove_exclude_list(manifest, list);
    }

    if decoded(manifest).as_deref().unwrap_or_default() == items {
        return false;
    }
    // `text` borrows the manifest for the rest of the write, so the
    // reconciliation reads the current entries from a copy.
    let current: Vec<String> = decoded(manifest)
        .as_deref()
        .unwrap_or_default()
        .to_vec();

    let text = manifest.document.text();
    match locate_sequence(text, &[block]) {
        Inline::Flow(collection) => {
            let rendered: Vec<String> = items
                .iter()
                .map(|item| render::render_value(item))
                .collect();
            manifest.document.set_text(flow::set_items(text.to_owned(), &collection, &rendered));
            *decoded(manifest) = Some(items.to_vec());
            return true;
        }
        // Rendering the whole block afresh would drop the comments an
        // inline value this writer cannot edit may hold, so leave it be;
        // the public writer refuses such a manifest outright.
        Inline::Unsupported => return false,
        Inline::Block => {}
    }

    if let Some(new_text) = reconcile_sequence_items(text, block, &current, items) {
        manifest.document.set_text(new_text);
        *decoded(manifest) = Some(items.to_vec());
        return true;
    }

    replace_exclude_sequence(manifest, block, items);
    *decoded(manifest) = Some(items.to_vec());
    true
}

fn set_nested_age_excludes(manifest: &mut Manifest, items: &[String]) -> bool {
    let current = manifest.exceptions.release_age.as_deref().unwrap_or_default();
    if current == items {
        return false;
    }
    let text = manifest.document.text();
    if matches!(locate_mapping(text, &["agePolicy"]), Inline::Unsupported)
        || matches!(locate_sequence(text, &["agePolicy", "exclude"]), Inline::Unsupported)
    {
        return false;
    }
    if items.is_empty() {
        remove_block_list_key(manifest, "agePolicy", "exclude");
        // A shadowed legacy list must not become active after the last exclusion is pruned.
        remove_exclude_list(manifest, MINIMUM_RELEASE_AGE_EXCLUDE);
        manifest.exceptions.release_age = None;
    } else {
        let updated = reconcile_nested_age_excludes(text, current, items)
            .unwrap_or_else(|| upsert_sequence_entry(text, "agePolicy", "exclude", items));
        manifest.document.set_text(updated);
        manifest.exceptions.release_age = Some(items.to_vec());
    }
    true
}

fn reconcile_nested_age_excludes(
    text: &str,
    current: &[String],
    items: &[String],
) -> Option<String> {
    let mapping = locate(text, &["agePolicy"])?;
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
    let ExcludeList { key: block, decoded } = list;
    let has_block = manifest.document.keys
        .iter()
        .any(|key| key == block);
    if !has_block {
        return false;
    }
    manifest.document.set_text(remove_top_level_block(manifest.document.text(), block));
    *decoded(manifest) = None;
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
) -> Option<crate::PrunedList> {
    prune_exclude_list(manifest, TRUST_POLICY_EXCLUDE, resolved)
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
    let current = (list.decoded)(manifest).as_deref().unwrap_or_default();
    if current.is_empty() {
        return None;
    }
    let pruned =
        pnpm_config::version_policy::drop_unresolved_package_version_specs(current, resolved);
    if pruned == current {
        return None;
    }
    let before = current.to_vec();
    set_exclude_list(manifest, list, &pruned)
        .then(|| crate::PrunedList { before, after: (!pruned.is_empty()).then_some(pruned) })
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
