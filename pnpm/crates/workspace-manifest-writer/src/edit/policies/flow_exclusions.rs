use super::super::batch::apply_splices;
use crate::model::Manifest;
use pnpm_config::version_policy::{
    ResolvedPackageVersions,
    drop_unresolved_spec,
};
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
    if text.contains('#')
        && let Some(edited) = prune_commented_list(text, &route, before, resolved)?
    {
        if pnpm_yaml_document_sync::parse(&edited)? != target {
            return Err(Box::new(Error::InvalidOperation(
                "The edit changed another trustPolicy setting".to_owned(),
            )));
        }
        return Ok(edited);
    }
    pnpm_yaml_document_sync::sync_parsed(text, &original, &target)
}

/// Positional replacement would move a survivor onto a removed item's comment.
fn prune_commented_list(
    text: &str,
    route: &Route<'_>,
    before: &[String],
    resolved: &ResolvedPackageVersions,
) -> Result<Option<String>, Box<Error>> {
    let document = Document::new(text).map_err(Error::from)?;
    let Some(list) = document.query_exact(route).map_err(Error::from)? else {
        return Ok(None);
    };
    if !matches!(list.kind(), FeatureKind::FlowSequence) || !document.extract(&list).contains('#') {
        return Ok(None);
    }
    let (mut cursor, limit) = list.location.byte_span;
    let mut edits = Vec::new();
    for (index, entry) in before.iter().enumerate() {
        let retained = drop_unresolved_spec(entry, resolved);
        if retained.as_ref() == Some(entry) {
            continue;
        }
        let Some((range, replacement)) = item_edit(&document, &route.with_key(index), retained)?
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
    route: &Route<'_>,
    retained: Option<String>,
) -> Result<Option<(Range<usize>, String)>, Box<Error>> {
    let Some(item) = document.query_exact(route).map_err(Error::from)? else {
        return Ok(None);
    };
    let (start, end) = item.location.byte_span;
    Ok(Some(match retained {
        Some(value) => (start..end, serde_json::Value::String(value).to_string()),
        None => (deletion_span(document.source(), start..end), String::new()),
    }))
}

fn deletion_span(text: &str, item: Range<usize>) -> Range<usize> {
    let line_start = text[..item.start]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let tail = text[item.end..].trim_start_matches([' ', '\t']);
    let after_comma = tail.strip_prefix(',');
    let remainder = after_comma.unwrap_or(tail);
    let end = text.len() - remainder.len();
    let line_end = remainder
        .find('\n')
        .map(|index| end + index + 1)
        .unwrap_or(text.len());
    let suffix = text[end..line_end].trim_start();
    if !suffix.is_empty() && !suffix.starts_with('#') {
        return item.start..end;
    }
    if after_comma.is_none()
        && let Some(comma) = leading_comma(&text[line_end..])
    {
        return item.start..line_end + comma + 1;
    }
    if text[line_start..item.start].trim().is_empty() {
        return line_start..line_end;
    }
    let comment = text[end..line_end].trim_end_matches(['\r', '\n']);
    item.start..end + comment.len()
}

fn leading_comma(text: &str) -> Option<usize> {
    let mut tail = text.trim_start();
    while tail.starts_with('#') {
        tail = tail.split_once('\n')?.1.trim_start();
    }
    tail.starts_with(',')
        .then_some(text.len() - tail.len())
}
