use super::{
    Error,
    edits,
    node_tags::NodeTags,
    source_keys::SourceKeys,
};
use serde_json::Value;
use yamlpath::{
    Document,
    FeatureKind,
    Route,
};

pub(super) struct ScopedSlice {
    pub(super) key: String,
    pub(super) pair_start: usize,
    pub(super) pair_end: usize,
}

#[derive(Default)]
enum TopLevelScope<'a> {
    #[default]
    Unset,
    Single {
        key: &'a str,
        full_removal: bool,
    },
    Multiple,
}

impl<'a> TopLevelScope<'a> {
    fn record(&mut self, key: &'a str, full_removal: bool) {
        *self = match *self {
            Self::Unset => Self::Single { key, full_removal },
            Self::Single { .. } | Self::Multiple => Self::Multiple,
        };
    }

    fn mark_multiple(&mut self) {
        *self = Self::Multiple;
    }
}

#[derive(Default)]
struct Changes<'a> {
    keys: SourceKeys,
    needs_source_keys: bool,
    top_level: TopLevelScope<'a>,
    additions: Vec<(Route<'a>, Value)>,
    removals: Vec<Route<'a>>,
    replacements: Vec<(Route<'a>, &'a Value)>,
}

pub(super) fn sync(
    mut document: Document,
    original: &Value,
    target: &Value,
) -> Result<(String, Option<ScopedSlice>), Box<Error>> {
    let mut changes = Changes::default();
    changes.collect(Route::default(), original, target);
    if changes.needs_source_keys {
        changes =
            Changes { keys: SourceKeys::new(document.source(), original)?, ..Default::default() };
        changes.collect(Route::default(), original, target);
    }
    let scoped = scoped_slice(&document, &changes, original, target);
    let edited = apply_changes(&mut document, changes)?;
    Ok((edited, scoped))
}

fn scoped_slice(
    document: &Document,
    changes: &Changes<'_>,
    original: &Value,
    target: &Value,
) -> Option<ScopedSlice> {
    if changes.needs_source_keys {
        return None;
    }
    let TopLevelScope::Single { key: top_key, full_removal: false } = changes.top_level else {
        return None;
    };
    let orig_len = original.as_object().map_or(0, serde_json::Map::len);
    if orig_len <= 1 || !target.is_object() {
        return None;
    }
    let source = document.source();
    if document.has_anchors()
        || source.contains('&')
        || has_potential_yaml_tag(source)
        || source.contains("<<")
    {
        return None;
    }
    let root = document
        .query_exact(&Route::default())
        .ok()??;
    if root.kind() != FeatureKind::BlockMapping {
        return None;
    }
    let pair = document
        .query_pretty(&Route::default().with_key(top_key))
        .ok()?;
    if pair.location.point_span.0.1 != 0 {
        return None;
    }
    let (pair_start, pair_end) = pair.location.byte_span;
    if !valid_slice_boundaries(source, pair_start, pair_end) {
        return None;
    }
    Some(ScopedSlice { key: top_key.to_owned(), pair_start, pair_end })
}

fn has_potential_yaml_tag(source: &str) -> bool {
    let bytes = source.as_bytes();
    bytes
        .iter()
        .enumerate()
        .any(|(index, &byte)| {
            byte == b'!'
                && (index == 0
                    || matches!(
                        bytes[index - 1],
                        b' ' | b'\t' | b'\n' | b'\r' | b'-' | b'?' | b':' | b'[' | b'{' | b',',
                    ))
        })
}

fn valid_slice_boundaries(source: &str, pair_start: usize, pair_end: usize) -> bool {
    let bytes = source.as_bytes();
    let start_ok = pair_start == 0 || bytes.get(pair_start - 1) == Some(&b'\n');
    let end_ok = pair_end > pair_start
        && (pair_end == source.len()
            || bytes.get(pair_end - 1) == Some(&b'\n')
            || matches!(bytes.get(pair_end), Some(b'\n' | b'\r')));
    start_ok && end_ok
}

fn apply_changes(document: &mut Document, changes: Changes<'_>) -> Result<String, Box<Error>> {
    let has_removals = !changes.removals.is_empty();
    let has_replacements = !changes.replacements.is_empty();
    let mut pending = Vec::new();
    for (route, addition) in changes.additions {
        edits::append(document, &mut pending, &route, &addition)?;
    }
    if !has_removals && !has_replacements {
        return edits::apply_text(document.source(), pending);
    }
    edits::apply(document, pending)?;
    let pending = changes.removals
        .into_iter()
        .map(|route| {
            document
                .removal_span(&route)
                .map(|range| (range, String::new()))
        })
        .collect::<Result<_, _>>()
        .map_err(Error::from)?;
    if !has_replacements {
        return edits::apply_text(document.source(), pending);
    }
    edits::apply(document, pending)?;
    let tags = NodeTags::new(document.source());
    let mut pending = Vec::new();
    for (route, target) in changes.replacements {
        edits::replace(document, &tags, &mut pending, &route, target)?;
    }
    edits::apply_text(document.source(), pending)
}

fn may_have_noncanonical_key(key: &str) -> bool {
    matches!(key, "null" | "true" | "false")
        || key
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_digit() || *byte == b'-')
}

impl<'a> Changes<'a> {
    fn collect(&mut self, route: Route<'a>, original: &'a Value, target: &'a Value) {
        if original == target {
            return;
        }
        match (original, target) {
            (Value::Object(original), Value::Object(target))
                if !original.is_empty() && !target.is_empty() =>
            {
                self.collect_mapping(route, original, target);
            }
            (Value::Array(original), Value::Array(target))
                if !original.is_empty() && !target.is_empty() =>
            {
                self.collect_sequence(route, original, target);
            }
            _ => self.replacements.push((route, target)),
        }
    }
    fn collect_mapping(
        &mut self,
        route: Route<'a>,
        original: &'a serde_json::Map<String, Value>,
        target: &'a serde_json::Map<String, Value>,
    ) {
        self.collect_existing_entries(&route, original, target);
        self.collect_added_entries(route, original, target);
    }

    fn collect_existing_entries(
        &mut self,
        route: &Route<'a>,
        original: &'a serde_json::Map<String, Value>,
        target: &'a serde_json::Map<String, Value>,
    ) {
        let is_root = route.is_empty();
        for (key, old) in original {
            let new = target.get(key);
            if new == Some(old) {
                continue;
            }
            if is_root {
                self.top_level.record(key.as_str(), new.is_none());
            }
            self.needs_source_keys |= may_have_noncanonical_key(key);
            let child = self.keys.child(route, key.as_str());
            match new {
                Some(new) => self.collect(child, old, new),
                None => self.removals.push(child),
            }
        }
    }

    fn collect_added_entries(
        &mut self,
        route: Route<'a>,
        original: &serde_json::Map<String, Value>,
        target: &serde_json::Map<String, Value>,
    ) {
        let added: serde_json::Map<String, Value> = target
            .iter()
            .filter(|(key, _)| !original.contains_key(*key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        if added.is_empty() {
            return;
        }
        if route.is_empty() {
            self.top_level.mark_multiple();
        }
        self.additions.push((route, Value::Object(added)));
    }
    fn collect_sequence(&mut self, route: Route<'a>, original: &'a [Value], target: &'a [Value]) {
        for (index, (old, new)) in original.iter().zip(target).enumerate() {
            if old != new {
                self.collect(route.with_key(index), old, new);
            }
        }
        for index in target.len()..original.len() {
            self.removals.push(route.with_key(index));
        }
        if target.len() > original.len() {
            self.additions.push((route, Value::Array(target[original.len()..].to_vec())));
        }
    }
}
