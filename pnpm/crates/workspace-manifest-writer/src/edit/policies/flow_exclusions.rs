use super::super::{
    batch::apply_splices,
    scanning::{
        Line,
        leading_comment_start,
        lines,
    },
};
use crate::model::Manifest;
use pnpm_config::version_policy::{
    ResolvedPackageVersions,
    prune_package_version_specs,
};
use pnpm_yaml_document_sync::NodeTags;
use std::ops::Range;
use yamlpatch::Error;
use yamlpath::{
    Document,
    FeatureKind,
    Route,
};

pub(super) fn prune(
    manifest: &Manifest,
    before: &[String],
    after: &[String],
    resolved: &ResolvedPackageVersions,
) -> Result<String, Box<Error>> {
    let text = manifest.document.text();
    let (pointer, route) = if manifest.exceptions.nested_trust {
        ("/trustPolicy/exclude", Route::default().with_key("trustPolicy").with_key("exclude"))
    } else {
        ("/trustPolicyExclude", Route::default().with_key("trustPolicyExclude"))
    };
    let original = pnpm_yaml_document_sync::parse(text)?;
    let mut target = original.clone();
    let list = target
        .pointer_mut(pointer)
        .ok_or_else(|| Error::InvalidOperation(format!("Missing exclusion list at {pointer}")))?;
    *list = serde_json::json!(after);
    pnpm_yaml_document_sync::sync_parsed_with(text, &original, &target, |document| {
        prune_commented_list(document, &route, before, resolved)
    })
}

struct Layout {
    lines: Vec<Line>,
    tags: NodeTags,
}

/// Positional replacement would move a survivor onto a removed item's comment.
fn prune_commented_list(
    document: &Document,
    route: &Route<'_>,
    before: &[String],
    resolved: &ResolvedPackageVersions,
) -> Result<Option<String>, Box<Error>> {
    let text = document.source();
    let Some(list) = document.query_exact(route).map_err(Error::from)? else {
        return Ok(None);
    };
    if !matches!(list.kind(), FeatureKind::FlowSequence) || !document.extract(&list).contains('#') {
        return Ok(None);
    }
    let (mut cursor, limit) = list.location.byte_span;
    let layout = Layout { lines: lines(text), tags: NodeTags::new(text) };
    let mut edits = Vec::new();
    let pruned = prune_package_version_specs(before, resolved);
    for (index, (entry, retained)) in before.iter().zip(pruned).enumerate() {
        if retained.as_ref() == Some(entry) {
            continue;
        }
        let Some((range, replacement)) =
            item_edit(document, &layout, &route.with_key(index), retained)?
        else {
            return Ok(None);
        };
        // An alias can resolve to a scalar outside this sequence.
        if range.start < cursor || range.end > limit {
            return Ok(None);
        }
        cursor = range.end;
        edits.push((range, replacement));
    }
    Ok(Some(apply_splices(text, edits)))
}

fn item_edit(
    document: &Document,
    layout: &Layout,
    route: &Route<'_>,
    retained: Option<String>,
) -> Result<Option<(Range<usize>, String)>, Box<Error>> {
    let Some(item) = document.query_exact(route).map_err(Error::from)? else {
        return Ok(None);
    };
    let (content_start, end) = item.location.byte_span;
    let range = layout.tags.node_start(content_start)..end;
    Ok(Some(match retained {
        Some(value) => (range, serde_json::Value::String(value).to_string()),
        None => {
            deletion_edit(document.source(), &layout.lines, range, item.location.point_span.1.0)
        }
    }))
}

fn deletion_edit(
    text: &str,
    all: &[Line],
    item: Range<usize>,
    last_row: usize,
) -> (Range<usize>, String) {
    let row = all.partition_point(|line| line.start <= item.start) - 1;
    let prefix = &text[all[row].start..item.start];
    let last = &all[last_row];
    let tail = text[item.end..last.content_end].trim_start_matches([' ', '\t']);
    let after_comma = tail.strip_prefix(',');
    let suffix = after_comma.unwrap_or(tail);
    let (from, to, indent) = if prefix.trim().is_empty() {
        (all[leading_comment_start(text, all, 0, row, |_| true)].start, last.end, prefix)
    } else {
        (item.start, last.content_end, "")
    };
    if !suffix.trim().is_empty() && !suffix.trim_start().starts_with('#') {
        return (from..skip_spaces(text, last.content_end - suffix.len()), indent.to_owned());
    }
    if after_comma.is_none()
        && let Some(comma) = leading_comma(text, last.end)
    {
        return (from..skip_spaces(text, comma + 1), text[to..comma].to_owned());
    }
    (from..to, String::new())
}

fn skip_spaces(text: &str, from: usize) -> usize {
    text.len()
        - text[from..]
            .trim_start_matches([' ', '\t'])
            .len()
}

fn leading_comma(text: &str, from: usize) -> Option<usize> {
    let mut tail = text[from..].trim_start();
    while tail.starts_with('#') {
        tail = tail.split_once('\n')?.1.trim_start();
    }
    tail.starts_with(',')
        .then_some(text.len() - tail.len())
}
