use super::{
    BatchReplaceMode,
    Inline,
    ManifestBatch,
    batch::apply_splices,
    scanning::{
        YAML_WHITESPACE,
        comment_start,
        locate,
        locate_mapping,
        strip_yaml_indent,
        structural_colon_index,
    },
    splice,
};
use crate::{
    flow,
    model::{
        CatalogEntries,
        Manifest,
    },
    render,
};
use indexmap::IndexMap;
use pnpm_yaml_document_sync::NodeTags;
use std::ops::Range;
use yamlpatch::{
    Op,
    Patch,
};
use yamlpath::{
    Component,
    Document,
    Route,
};

/// Upsert `name → specifier` entries into `configDependencies:` in one pass.
pub(crate) fn add_config_dependencies<'a>(
    manifest: &mut Manifest,
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<bool, Box<yamlpatch::Error>> {
    const BLOCK: &str = "configDependencies";
    let mut batch = ManifestBatch::new(manifest);
    let mut fallbacks = Vec::new();
    let mut changed = false;
    for (name, specifier) in entries {
        let matches = manifest.config_dependencies
            .as_ref()
            .and_then(|deps| deps.get(name))
            .map(String::as_str)
            == Some(specifier);
        if matches {
            continue;
        }
        let rendered = render::render_value(specifier);
        if batch
            .upsert_leaf(&[BLOCK], name, &rendered, BatchReplaceMode::ReplaceScalar)
            .is_none()
        {
            fallbacks.push((vec![BLOCK.to_string()], name.to_string(), specifier.to_string()));
        }
        manifest.config_dependencies
            .get_or_insert_with(IndexMap::new)
            .insert(name.to_string(), specifier.to_string());
        changed = true;
    }
    batch.finish(manifest, &fallbacks)?;
    Ok(changed)
}

/// Upsert `selector → specifier` entries into `overrides:` in one pass.
pub(crate) fn add_overrides_batch<'a>(
    manifest: &mut Manifest,
    entries: impl IntoIterator<Item = (&'a str, String)>,
) -> Result<bool, Box<yamlpatch::Error>> {
    let path = manifest.document.sections.overrides();
    let mut batch = ManifestBatch::new(manifest);
    let mut fallbacks = Vec::new();
    let mut changed = false;
    for (selector, specifier) in entries {
        changed |= upsert_override_in_batch(
            &mut batch,
            manifest,
            path,
            selector,
            &specifier,
            &mut fallbacks,
        );
    }
    batch.finish(manifest, &fallbacks)?;
    Ok(changed)
}

fn upsert_override_in_batch(
    batch: &mut ManifestBatch,
    manifest: &mut Manifest,
    path: &[&str],
    selector: &str,
    specifier: &str,
    fallbacks: &mut Vec<(Vec<String>, String, String)>,
) -> bool {
    let matches = manifest.overrides
        .as_ref()
        .and_then(|deps| deps.get(selector))
        .map(String::as_str)
        == Some(specifier);
    if matches {
        return false;
    }
    let rendered = render::render_value(specifier);
    let changed = if path.len() > 1 {
        batch.set_nested_entry(path, selector, &rendered, &serde_json::Value::from(specifier))
    } else {
        if batch.upsert_leaf(path, selector, &rendered, BatchReplaceMode::ReplaceScalar).is_none() {
            fallbacks.push((
                path.iter()
                    .map(ToString::to_string)
                    .collect(),
                selector.to_string(),
                specifier.to_string(),
            ));
        }
        true
    };
    if changed {
        manifest.overrides
            .get_or_insert_with(IndexMap::new)
            .insert(selector.to_string(), specifier.to_string());
    }
    changed
}

/// Where a catalog's entries live (or should be created) in the manifest.
pub(super) enum Target {
    /// The top-level `catalog:` shorthand for the default catalog.
    Shorthand(&'static [&'static str]),
    /// A named catalog `catalogs.<name>` (including an explicit `default`),
    /// with the key path of the mapping holding its entries.
    Named { name: String, path: Vec<String> },
}

impl Target {
    pub(super) fn named(catalogs: &CatalogEntries, name: &str) -> Self {
        let path = catalogs
            .named_path(name)
            .into_iter()
            .map(str::to_string)
            .collect();
        Target::Named { name: name.to_string(), path }
    }

    /// The key path of the mapping holding this catalog's entries.
    pub(super) fn path(&self) -> Vec<&str> {
        match self {
            Target::Shorthand(path) => path.to_vec(),
            Target::Named { path, .. } => path
                .iter()
                .map(String::as_str)
                .collect(),
        }
    }
}

pub(super) fn target_map<'a>(
    catalogs: &'a CatalogEntries,
    target: &Target,
) -> &'a IndexMap<String, String> {
    match target {
        Target::Shorthand(_) => catalogs.default.as_ref().expect("catalog shorthand present"),
        Target::Named { name, .. } => catalogs.named
            .as_ref()
            .expect("catalogs present")
            .get(name)
            .expect("named catalog present"),
    }
}

pub(super) fn target_map_mut<'a>(
    catalogs: &'a mut CatalogEntries,
    target: &Target,
) -> &'a mut IndexMap<String, String> {
    match target {
        Target::Shorthand(_) => catalogs.default.as_mut().expect("catalog shorthand present"),
        Target::Named { name, .. } => catalogs.named
            .as_mut()
            .expect("catalogs present")
            .get_mut(name)
            .expect("named catalog present"),
    }
}

/// Replace existing fallback entries in one document parse and one sorted
/// splice pass, handling YAML tags and multi-line block scalars that the line
/// editor falls back on.
pub(super) fn replace_values_batch(
    text: &str,
    fallbacks: &[(Vec<String>, String, String)],
) -> Result<String, Box<yamlpatch::Error>> {
    if fallbacks.is_empty() {
        return Ok(text.to_string());
    }
    let mut latest = std::collections::HashMap::new();
    for (idx, (path, key, _)) in fallbacks.iter().enumerate() {
        latest.insert((path.as_slice(), key.as_str()), idx);
    }
    let document =
        Document::new(text.to_string()).map_err(yamlpatch::Error::from).map_err(Box::new)?;
    let tags = NodeTags::new(text);
    let mut splices = Vec::with_capacity(latest.len());
    for (idx, (path, key, specifier)) in fallbacks.iter().enumerate() {
        if latest.get(&(path.as_slice(), key.as_str())) != Some(&idx) {
            continue;
        }
        let components: Vec<Component> = path
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(key.as_str()))
            .map(std::convert::Into::into)
            .map(Component::Key)
            .collect();
        splices.push(fallback_splice(&document, &tags, &Route::from(components), specifier)?);
    }
    let mut out = apply_splices(text, splices);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Document::new(out.clone()).map_err(yamlpatch::Error::from).map_err(Box::new)?;
    Ok(out)
}

fn fallback_splice(
    document: &Document,
    tags: &NodeTags,
    route: &Route<'_>,
    specifier: &str,
) -> Result<(Range<usize>, String), Box<yamlpatch::Error>> {
    let feature = yamlpatch::route_to_feature_pretty(route, document).map_err(Box::new)?;
    let value_start = yamlpatch::route_to_feature_exact(route, document)
        .map_err(Box::new)?
        .map(|value| tags.node_start(value.location.byte_span.0));
    let with_ws = document.extract_with_leading_whitespace(&feature);
    let ws_start =
        feature.location.byte_span.0 - (with_ws.len() - document.extract(&feature).len());
    let Some(colon_pos) = find_key_value_colon(with_ws, ws_start, &feature, value_start) else {
        return Ok((
            feature.location.byte_span.0..feature.location.byte_span.1,
            render::render_value(specifier),
        ));
    };
    let span = ws_start..feature.location.byte_span.1;
    let key_indent = yamlpatch::extract_leading_whitespace(document, &feature);
    Ok((span, format_rendered_block_or_scalar(&with_ws[..=colon_pos], key_indent, specifier)))
}

fn find_key_value_colon(
    with_ws: &str,
    ws_start: usize,
    feature: &yamlpath::Feature,
    value_start: Option<usize>,
) -> Option<usize> {
    match value_start {
        Some(value_start) if value_start > feature.location.byte_span.0 => {
            let prefix_end = (value_start - ws_start).min(with_ws.len());
            with_ws[..prefix_end].rfind(':')
        }
        Some(_) => None,
        None => with_ws.rfind(':'),
    }
}

fn format_rendered_block_or_scalar(key_part: &str, key_indent: &str, specifier: &str) -> String {
    if specifier.ends_with("\n\n") {
        let quoted =
            serde_json::to_string(specifier).expect("serializing a string scalar never fails");
        return format!("{key_part} {quoted}");
    }
    let serialized = yaml_serde::to_string(&yaml_serde::Value::from(specifier))
        .expect("serializing a string scalar to YAML never fails");
    let trimmed = serialized.strip_suffix('\n').unwrap_or(&serialized);
    let Some((header, body)) = trimmed.split_once('\n') else {
        return format!("{key_part} {trimmed}");
    };
    let mut out = format!("{key_part} {header}");
    for line in body.split('\n') {
        out.push('\n');
        if !line.is_empty() {
            out.push_str(key_indent);
            out.push_str(line);
        }
    }
    out
}

/// Replace `dep`'s scalar value in `path` via `yamlpatch`, preserving comments
/// and handling YAML constructs the line editor falls back on.
pub(super) fn replace_value_at(
    text: &str,
    path: &[&str],
    dep: &str,
    specifier: &str,
) -> Result<String, Box<yamlpatch::Error>> {
    replace_scalar_at(text, path, dep, yaml_serde::Value::from(specifier))
}

/// [`replace_value_at`] for an arbitrary scalar value, so non-string blocks
/// (e.g. `allowBuilds`'s booleans) can reuse the same comment-preserving
/// splice.
fn replace_scalar_at(
    text: &str,
    path: &[&str],
    dep: &str,
    value: yaml_serde::Value,
) -> Result<String, Box<yamlpatch::Error>> {
    if let Inline::Flow(collection) = locate_mapping(text, path) {
        let value_text = yaml_serde::to_string(&value)
            .expect("serializing a scalar to YAML never fails")
            .trim_end()
            .to_string();
        return Ok(flow::upsert(text, &collection, dep, &value_text));
    }
    let document =
        Document::new(text.to_string()).map_err(yamlpatch::Error::from).map_err(Box::new)?;
    let components: Vec<Component> = path
        .iter()
        .copied()
        .chain(std::iter::once(dep))
        .map(std::convert::Into::into)
        .map(Component::Key)
        .collect();
    let patch = Patch { route: Route::from(components), operation: Op::Replace(value) };
    let patched = yamlpatch::apply_yaml_patches(&document, &[patch]).map_err(Box::new)?;
    Ok(patched.source().to_string())
}

/// Insert `dep: value_text` into the mapping at `path` for already-rendered value
/// text, so non-string blocks (e.g. `allowBuilds`'s `true` / `false`) can reuse
/// the reorder-aware splice without going through [`render::render_value`].
///
/// A block-style mapping gains a new entry line; a single-line flow mapping
/// is rebuilt with the entry upserted, since a flow mapping the caller
/// thought was entry-less may well already hold `dep`.
pub(super) fn write_rendered_entry_at(
    text: &str,
    path: &[&str],
    dep: &str,
    value_text: &str,
) -> String {
    if let Inline::Flow(collection) = locate_mapping(text, path) {
        return flow::upsert(text, &collection, dep, value_text);
    }
    let mapping = locate(text, path).expect("mapping exists");
    let existing: Vec<String> = mapping.entries
        .iter()
        .map(|entry| entry.key.clone())
        .collect();
    let order = render::target_order(&existing, &[dep.to_string()]);
    let position = order
        .iter()
        .position(|key| key == dep)
        .expect("dep is in the merged order");

    let line = format!(
        "{}{}: {}\n",
        " ".repeat(mapping.entry_indent),
        render::render_value(dep),
        value_text,
    );
    let offset = if position == 0 {
        mapping.body_start
    } else {
        let predecessor = &order[position - 1];
        mapping.entries
            .iter()
            .find(|entry| &entry.key == predecessor)
            .expect("predecessor entry exists")
            .removal
            .end
    };
    splice(text, offset, &line)
}

/// Rewrite an entry's value in place under `path`, replacing the whole
/// value (a scalar line or a sub-block) with `value_text`, preserving the
/// key's text/quoting and any trailing comment. Used for `permissions` and
/// `allowBuilds` instead of the `yamlpatch` route, which rejects a key
/// containing `:` (an artifact pkgId such as `foo@https://example.com/foo.tgz`).
/// A block-valued entry (`skills:` with nested `- item` lines) is replaced
/// with the rendered value in one pass, so no nested line survives.
pub(super) fn replace_value_text_at(
    text: &str,
    path: &[&str],
    key: &str,
    value_text: &str,
) -> String {
    let mapping = locate(text, path).expect("mapping exists");
    let entry = mapping.entries
        .iter()
        .find(|entry| entry.key == key)
        .expect("entry exists");
    let line = &text[entry.line_start..entry.line_end];
    let content = line.strip_suffix('\n').unwrap_or(line);
    let indent_len = content.len() - strip_yaml_indent(content).len();
    let colon = indent_len
        + structural_colon_index(&content[indent_len..]).expect("entry line has a delimiter");
    let new_line = format_replaced_line(content, colon, value_text);
    // A block-valued entry's sub-block ends past its own line; ending the
    // span at `line_end` would leave the nested lines behind.
    let value_span_end =
        if entry.block_end > entry.line_end { entry.block_end } else { entry.line_end };

    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..entry.line_start]);
    out.push_str(&new_line);
    out.push_str(&text[value_span_end..]);
    out
}

/// Key and replacement value formatted into a line, keeping any trailing
/// comment on the original entry.
pub(super) fn format_replaced_line(content: &str, colon: usize, value_text: &str) -> String {
    let key_text = content[..colon].trim_end_matches(YAML_WHITESPACE);
    // Preserve any trailing comment, and replace the whole value.
    // Ending the value at its first whitespace would truncate a
    // multi-word plain scalar and leave the tail behind as garbage,
    // `allowBuilds` entries carry exactly such a value while they still
    // hold pnpm's `set this to true or false` placeholder.
    let after = strip_yaml_indent(&content[colon + 1..]);
    let trailing = match comment_start(after) {
        Some(idx) => format!(" {}", &after[idx..]),
        None => String::new(),
    };
    format!("{key_text}: {value_text}{trailing}\n")
}

#[cfg(test)]
mod tests;
