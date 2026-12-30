use std::{
    collections::HashMap,
    ops::Range,
};

use super::key_order::KeyOrderState;
use crate::flow;

enum FlowValue {
    Raw { raw_entry: Option<String>, value_span: Option<Range<usize>>, value_text: String },
    Nested(Box<FlowMap>),
}

struct FlowEntry {
    key: String,
    key_prefix: String,
    value: FlowValue,
    removed: bool,
}

/// In-memory editor for a single-line flow mapping (`{ ... }`), preserving
/// untouched entry text and custom outer spacing for nested-only edits.
pub(super) struct FlowMap {
    span: Range<usize>,
    entries: Vec<FlowEntry>,
    key_index: HashMap<String, usize>,
    order: KeyOrderState,
    own_dirty: bool,
}

impl FlowMap {
    pub(super) fn from_collection(text: &str, collection: &flow::Collection) -> Self {
        let mut entries = Vec::new();
        let mut key_index = HashMap::new();
        let mut keys = Vec::new();
        for (idx, (key, key_prefix, raw_entry, value_span)) in
            collection.mapping_raw_entries(text).enumerate()
        {
            keys.push(key.to_string());
            key_index.insert(key.to_string(), idx);
            let value_text = text[value_span.clone()].to_string();
            entries.push(FlowEntry {
                key: key.to_string(),
                key_prefix: key_prefix.to_string(),
                value: FlowValue::Raw {
                    raw_entry: Some(raw_entry.to_string()),
                    value_span: Some(value_span),
                    value_text,
                },
                removed: false,
            });
        }
        Self {
            span: collection.span().clone(),
            entries,
            key_index,
            order: KeyOrderState::new(keys),
            own_dirty: false,
        }
    }

    pub(super) fn empty() -> Self {
        Self {
            span: 0..0,
            entries: Vec::new(),
            key_index: HashMap::new(),
            order: KeyOrderState::new(Vec::new()),
            own_dirty: true,
        }
    }

    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.key_index.contains_key(key)
    }

    pub(super) fn upsert_scalar(&mut self, key: &str, value_text: &str) {
        self.own_dirty = true;
        if let Some(&idx) = self.key_index.get(key) {
            self.entries[idx].value = FlowValue::Raw {
                raw_entry: None,
                value_span: None,
                value_text: flow::in_flow(value_text).into_owned(),
            };
            return;
        }
        let _ = self.order.slot_for(key, self.entries.len());
        let idx = self.entries.len();
        self.key_index.insert(key.to_string(), idx);
        self.entries.push(FlowEntry {
            key: key.to_string(),
            key_prefix: format!("{}:", flow::render_key(key)),
            value: FlowValue::Raw {
                raw_entry: None,
                value_span: None,
                value_text: flow::in_flow(value_text).into_owned(),
            },
            removed: false,
        });
    }

    pub(super) fn remove(&mut self, key: &str) -> bool {
        let Some(idx) = self.key_index.remove(key) else {
            return false;
        };
        self.entries[idx].removed = true;
        self.own_dirty = true;
        true
    }

    pub(super) fn navigate_nested(&mut self, text: &str, key: &str) -> Option<&mut FlowMap> {
        if let Some(&idx) = self.key_index.get(key) {
            return convert_entry_to_nested(text, &mut self.entries[idx]);
        }
        self.own_dirty = true;
        let _ = self.order.slot_for(key, self.entries.len());
        let idx = self.entries.len();
        self.key_index.insert(key.to_string(), idx);
        self.entries.push(FlowEntry {
            key: key.to_string(),
            key_prefix: format!("{}:", flow::render_key(key)),
            value: FlowValue::Nested(Box::new(FlowMap::empty())),
            removed: false,
        });
        match &mut self.entries[idx].value {
            FlowValue::Nested(map) => Some(map),
            FlowValue::Raw { .. } => None,
        }
    }

    pub(super) fn push_splices(&self, splices: &mut Vec<(Range<usize>, String)>) -> usize {
        if self.own_dirty {
            splices.push((self.span.clone(), self.render()));
            return self.span.end;
        }
        let mut max_end = 0usize;
        for entry in &self.entries {
            if !entry.removed
                && let FlowValue::Nested(nested) = &entry.value
            {
                max_end = max_end.max(nested.push_splices(splices));
            }
        }
        max_end
    }

    pub(super) fn render(&self) -> String {
        let mut active: Vec<&FlowEntry> = self.entries
            .iter()
            .filter(|entry| !entry.removed)
            .collect();
        if !self.order.is_unordered() {
            self.order.sort_by_key(&mut active, |entry| &entry.key);
        }
        if active.is_empty() {
            return "{}".to_string();
        }
        let mut out = String::from("{ ");
        for (position, entry) in active.iter().enumerate() {
            if position > 0 {
                out.push_str(", ");
            }
            entry.render_into(&mut out);
        }
        out.push_str(" }");
        out
    }
}

fn convert_entry_to_nested<'entry>(
    text: &str,
    entry: &'entry mut FlowEntry,
) -> Option<&'entry mut FlowMap> {
    if let FlowValue::Raw { value_span, .. } = &entry.value {
        let span = value_span.as_ref()?;
        let collection =
            flow::parse(text, span.start).filter(|col| col.kind() == flow::Kind::Mapping)?;
        let nested = FlowMap::from_collection(text, &collection);
        entry.value = FlowValue::Nested(Box::new(nested));
    }
    match &mut entry.value {
        FlowValue::Nested(map) => Some(map),
        FlowValue::Raw { .. } => None,
    }
}

impl FlowEntry {
    fn render_into(&self, out: &mut String) {
        match &self.value {
            FlowValue::Raw { raw_entry: Some(raw), .. } => out.push_str(raw),
            FlowValue::Raw {
                raw_entry: None,
                value_text,
                value_span: _,
            } => {
                out.push_str(&self.key_prefix);
                out.push(' ');
                out.push_str(value_text);
            }
            FlowValue::Nested(map) => {
                out.push_str(&self.key_prefix);
                out.push(' ');
                out.push_str(&map.render());
            }
        }
    }
}
