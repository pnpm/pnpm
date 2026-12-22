use std::collections::HashMap;

use super::{
    block_map::ReplaceMode,
    key_order::KeyOrderState,
};
use crate::render;

/// A newly created YAML mapping block (top-level or nested) accumulated in
/// memory and rendered once at flush time.
pub(super) struct NewBlock {
    indent: usize,
    entries: Vec<NewEntry>,
    key_index: HashMap<String, usize>,
    order: KeyOrderState,
}

pub(super) enum NewEntry {
    Leaf { key: String, value_text: String },
    SubBlock { key: String, block: NewBlock },
}

impl NewEntry {
    pub(super) fn key(&self) -> &str {
        match self {
            Self::Leaf { key, .. } | Self::SubBlock { key, .. } => key,
        }
    }

    pub(super) fn render_into(&self, spaces: &str, out: &mut String) {
        match self {
            Self::Leaf { key, value_text } => {
                out.push_str(spaces);
                out.push_str(&render::render_value(key));
                out.push_str(": ");
                out.push_str(value_text);
                out.push('\n');
            }
            Self::SubBlock { key, block } => {
                out.push_str(spaces);
                out.push_str(&render::render_value(key));
                out.push_str(":\n");
                block.render_into(out);
            }
        }
    }
}

impl NewBlock {
    pub(super) fn new(indent: usize) -> Self {
        Self {
            indent,
            entries: Vec::new(),
            key_index: HashMap::new(),
            order: KeyOrderState::new(Vec::new()),
        }
    }

    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.key_index.contains_key(key)
    }

    pub(super) fn upsert_leaf_with_mode(
        &mut self,
        key: &str,
        value_text: String,
        mode: ReplaceMode,
    ) -> bool {
        if matches!(mode, ReplaceMode::SkipIfPresent) && self.key_index.contains_key(key) {
            return false;
        }
        self.upsert_leaf(key, value_text);
        true
    }

    pub(super) fn upsert_leaf(&mut self, key: &str, value_text: String) {
        if let Some(&idx) = self.key_index.get(key) {
            self.entries[idx] = NewEntry::Leaf { key: key.to_string(), value_text };
            return;
        }
        let _ = self.order.slot_for(key, self.entries.len());
        let idx = self.entries.len();
        self.key_index.insert(key.to_string(), idx);
        self.entries.push(NewEntry::Leaf { key: key.to_string(), value_text });
    }

    pub(super) fn get_or_create_subblock(&mut self, key: &str) -> Option<&mut NewBlock> {
        if let Some(&idx) = self.key_index.get(key) {
            return match &mut self.entries[idx] {
                NewEntry::SubBlock { block, .. } => Some(block),
                NewEntry::Leaf { .. } => None,
            };
        }
        let _ = self.order.slot_for(key, self.entries.len());
        let idx = self.entries.len();
        self.key_index.insert(key.to_string(), idx);
        let child_indent = self.indent + 2;
        self.entries.push(NewEntry::SubBlock {
            key: key.to_string(),
            block: NewBlock::new(child_indent),
        });
        match &mut self.entries[idx] {
            NewEntry::SubBlock { block, .. } => Some(block),
            NewEntry::Leaf { .. } => None,
        }
    }

    pub(super) fn render_into(&self, out: &mut String) {
        let mut order: Vec<usize> = (0..self.entries.len()).collect();
        self.order.sort_by_key(&mut order, |&idx| self.entries[idx].key());
        let spaces = " ".repeat(self.indent);
        for idx in order {
            self.entries[idx].render_into(&spaces, out);
        }
    }
}
