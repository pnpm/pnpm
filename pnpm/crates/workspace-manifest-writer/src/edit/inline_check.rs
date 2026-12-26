use super::{
    document_root_is_inline,
    entry_scan::top_level_keys,
    scanning::{
        Line,
        block_end,
        child_indent,
        inline_value_on_line,
        lines,
        mapping_at,
        structural_indent,
    },
};
use crate::flow;
use std::{
    collections::HashMap,
    ops::Range,
};

/// Cached container classification for a resolved YAML path.
enum CachedContainer {
    Missing,
    Unsupported,
    Flow(HashMap<String, usize>),
    Block { entries: HashMap<String, (usize, Range<usize>)>, indent: usize },
}

struct InlineCheckIndex<'text, 'path> {
    text: &'text str,
    all: Vec<Line>,
    top_keys: HashMap<String, usize>,
    parents: HashMap<&'path [&'path str], CachedContainer>,
}

/// The first path in `paths` whose value uses an inline YAML shape that none
/// of the writers can edit in place.
pub(crate) fn first_unsupported_inline_key(text: &str, paths: &[&[&str]]) -> Option<String> {
    let first = paths.first()?;
    if document_root_is_inline(text) {
        return Some(first.join("."));
    }
    let all = lines(text);
    let top_keys = top_level_keys(text, &all);
    let mut index = InlineCheckIndex { text, all, top_keys, parents: HashMap::new() };
    paths
        .iter()
        .find(|path| is_unsupported(&mut index, path))
        .map(|path| path.join("."))
}

fn is_unsupported<'path>(
    index: &mut InlineCheckIndex<'_, 'path>,
    path: &'path [&'path str],
) -> bool {
    let Some((&key, parent)) = path.split_last() else {
        return false;
    };
    if parent.is_empty() {
        let Some(&idx) = index.top_keys.get(key) else {
            return false;
        };
        return is_line_inline_unsupported(index.text, index.all[idx].start);
    }
    resolve_parent(index, parent);
    match &index.parents[parent] {
        CachedContainer::Missing | CachedContainer::Unsupported => false,
        CachedContainer::Flow(starts) => starts
            .get(key)
            .is_some_and(|&offset| flow::parse(index.text, offset).is_none()),
        CachedContainer::Block { entries, .. } => entries
            .get(key)
            .is_some_and(|&(line_start, _)| is_line_inline_unsupported(index.text, line_start)),
    }
}

fn is_line_inline_unsupported(text: &str, line_start: usize) -> bool {
    inline_value_on_line(text, line_start).is_some_and(|offset| flow::parse(text, offset).is_none())
}

fn resolve_parent<'path>(index: &mut InlineCheckIndex<'_, 'path>, path: &'path [&'path str]) {
    if index.parents.contains_key(path) {
        return;
    }
    let Some((&key, grandparent)) = path.split_last() else {
        return;
    };
    let container = if grandparent.is_empty() {
        resolve_top_level(index, key)
    } else {
        resolve_parent(index, grandparent);
        resolve_nested(index, grandparent, key)
    };
    index.parents.insert(path, container);
}

fn resolve_top_level(index: &InlineCheckIndex<'_, '_>, key: &str) -> CachedContainer {
    let Some(&key_idx) = index.top_keys.get(key) else {
        return CachedContainer::Missing;
    };
    if let Some(offset) = inline_value_on_line(index.text, index.all[key_idx].start) {
        return classify_flow_mapping(index.text, offset);
    }
    let end_idx = block_end(index.text, &index.all, key_idx, index.all.len(), 0);
    let indent = child_indent(index.text, &index.all, key_idx, end_idx, 0);
    build_block_container(index.text, &index.all, key_idx, end_idx, indent)
}

fn resolve_nested(
    index: &InlineCheckIndex<'_, '_>,
    grandparent: &[&str],
    key: &str,
) -> CachedContainer {
    match &index.parents[grandparent] {
        CachedContainer::Missing | CachedContainer::Unsupported => CachedContainer::Missing,
        CachedContainer::Flow(starts) => match starts.get(key) {
            Some(&offset) => classify_flow_mapping(index.text, offset),
            None => CachedContainer::Missing,
        },
        CachedContainer::Block { entries, indent } => {
            let Some(&(line_start, ref body_range)) = entries.get(key) else {
                return CachedContainer::Missing;
            };
            if let Some(offset) = inline_value_on_line(index.text, line_start) {
                return classify_flow_mapping(index.text, offset);
            }
            let key_idx = body_range.start - 1;
            let child_indent_val = (body_range.start..body_range.end)
                .find_map(|idx| structural_indent(index.all[idx].content(index.text)))
                .unwrap_or(*indent + 2);
            build_block_container(index.text, &index.all, key_idx, body_range.end, child_indent_val)
        }
    }
}

fn classify_flow_mapping(text: &str, offset: usize) -> CachedContainer {
    match flow::parse(text, offset) {
        Some(collection) if collection.kind() == flow::Kind::Mapping => {
            let starts = collection
                .value_starts()
                .map(|(entry_key, start)| (entry_key.to_string(), start))
                .collect();
            CachedContainer::Flow(starts)
        }
        Some(_) | None => CachedContainer::Unsupported,
    }
}

fn build_block_container(
    text: &str,
    all: &[Line],
    key_idx: usize,
    end_idx: usize,
    indent: usize,
) -> CachedContainer {
    let mapping = mapping_at(text, all, key_idx, end_idx, indent);
    let entries = mapping.entries
        .into_iter()
        .map(|entry| (entry.key, (entry.line_start, entry.body_lines)))
        .collect();
    CachedContainer::Block { entries, indent }
}
