use std::{
    collections::HashMap,
    ops::Range,
};

use super::key_order::KeyOrderState;
use crate::{
    flow,
    render,
};

enum FlowValue {
    Raw { raw_entry: Option<String>, value_text: String },
    Nested(Box<FlowMap>),
}

struct FlowEntry {
    key: String,
    key_prefix: String,
    value: FlowValue,
    removed: bool,
}

/// In-memory editor for a single-line flow mapping (`{ ... }`), preserving
/// untouched entry text and applying batched upserts and removals in one render.
pub(super) struct FlowMap {
    span: Range<usize>,
    entries: Vec<FlowEntry>,
    key_index: HashMap<String, usize>,
    order: KeyOrderState,
    dirty: bool,
}

impl FlowMap {
    pub(super) fn from_collection(text: &str, collection: &flow::Collection) -> Self {
        let mut entries = Vec::new();
        let mut key_index = HashMap::new();
        let mut keys = Vec::new();
        for (idx, (key, key_prefix, raw_entry, raw_value)) in
            collection.mapping_raw_entries(text).enumerate()
        {
            keys.push(key.to_string());
            key_index.insert(key.to_string(), idx);
            entries.push(FlowEntry {
                key: key.to_string(),
                key_prefix: key_prefix.to_string(),
                value: FlowValue::Raw {
                    raw_entry: Some(raw_entry.to_string()),
                    value_text: raw_value.to_string(),
                },
                removed: false,
            });
        }
        Self {
            span: collection.span().clone(),
            entries,
            key_index,
            order: KeyOrderState::new(keys),
            dirty: false,
        }
    }

    pub(super) fn empty() -> Self {
        Self {
            span: 0..0,
            entries: Vec::new(),
            key_index: HashMap::new(),
            order: KeyOrderState::new(Vec::new()),
            dirty: true,
        }
    }

    pub(super) fn span(&self) -> &Range<usize> {
        &self.span
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.key_index.contains_key(key)
    }

    pub(super) fn upsert_scalar(&mut self, key: &str, value_text: &str) {
        self.dirty = true;
        if let Some(&idx) = self.key_index.get(key) {
            self.entries[idx].value =
                FlowValue::Raw { raw_entry: None, value_text: value_text.to_string() };
            return;
        }
        let _ = self.order.slot_for(key, self.entries.len());
        let idx = self.entries.len();
        self.key_index.insert(key.to_string(), idx);
        self.entries.push(FlowEntry {
            key: key.to_string(),
            key_prefix: format!("{}:", render::render_value(key)),
            value: FlowValue::Raw { raw_entry: None, value_text: value_text.to_string() },
            removed: false,
        });
    }

    pub(super) fn remove(&mut self, key: &str) -> bool {
        let Some(idx) = self.key_index.remove(key) else {
            return false;
        };
        self.entries[idx].removed = true;
        self.dirty = true;
        true
    }

    pub(super) fn navigate_nested(&mut self, key: &str) -> Option<&mut FlowMap> {
        self.dirty = true;
        if let Some(&idx) = self.key_index.get(key) {
            return convert_entry_to_nested(&mut self.entries[idx]);
        }
        let _ = self.order.slot_for(key, self.entries.len());
        let idx = self.entries.len();
        self.key_index.insert(key.to_string(), idx);
        self.entries.push(FlowEntry {
            key: key.to_string(),
            key_prefix: format!("{}:", render::render_value(key)),
            value: FlowValue::Nested(Box::new(FlowMap::empty())),
            removed: false,
        });
        match &mut self.entries[idx].value {
            FlowValue::Nested(map) => Some(map),
            FlowValue::Raw { .. } => None,
        }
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

fn convert_entry_to_nested(entry: &mut FlowEntry) -> Option<&mut FlowMap> {
    if let FlowValue::Raw { value_text, .. } = &entry.value {
        let collection =
            flow::parse(value_text, 0).filter(|col| col.kind() == flow::Kind::Mapping)?;
        let nested = FlowMap::from_collection(value_text, &collection);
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
            FlowValue::Raw { raw_entry: None, value_text } => {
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
