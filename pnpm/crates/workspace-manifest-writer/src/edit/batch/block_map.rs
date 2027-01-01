use super::{
    flow_map::FlowMap,
    key_order::KeyOrderState,
    new_block::{
        NewBlock,
        NewEntry,
    },
};
use crate::{
    edit::{
        inline_value::inline_value_at,
        mapping::format_replaced_line,
        scanning::{
            Line,
            Mapping,
            YAML_WHITESPACE,
            closes_on_line,
            comment_start,
            strip_yaml_indent,
            structural_colon_index,
            structural_indent,
        },
    },
    flow,
};
use std::{
    collections::HashMap,
    ops::Range,
};

#[derive(Clone, Copy)]
pub(crate) enum ReplaceMode {
    SkipIfPresent,
    ReplaceLine,
    ReplaceScalar,
}

#[derive(Clone, Copy)]
enum EntryTarget {
    Existing(usize),
    Inserted { slot: usize, idx: usize },
}

pub(super) enum ExistingEdit {
    Unchanged,
    Replaced { range: Range<usize>, text: String },
    SubBlock(Box<BlockMapState>),
    SubFlow(Box<FlowMap>),
}

pub(super) struct ExistingEntry {
    pub(super) line_start: usize,
    pub(super) line_end: usize,
    pub(super) removal_end: usize,
    pub(super) body_lines: Range<usize>,
    pub(super) edit: ExistingEdit,
}

/// Batched edit state for an existing block-style YAML mapping.
pub(super) struct BlockMapState {
    body_start: usize,
    entry_indent: usize,
    existing: Vec<ExistingEntry>,
    key_index: HashMap<String, EntryTarget>,
    removed_keys: Vec<String>,
    slots: Vec<Vec<NewEntry>>,
    order: KeyOrderState,
}

impl BlockMapState {
    pub(super) fn from_mapping(mapping: Mapping) -> Self {
        let count = mapping.entries.len();
        let mut keys = Vec::with_capacity(count);
        let mut existing = Vec::with_capacity(count);
        let mut key_index = HashMap::with_capacity(count);
        for (idx, entry) in mapping.entries.into_iter().enumerate() {
            keys.push(entry.key.clone());
            key_index.insert(entry.key.clone(), EntryTarget::Existing(idx));
            existing.push(ExistingEntry {
                line_start: entry.line_start,
                line_end: entry.line_end,
                removal_end: entry.removal.end,
                body_lines: entry.body_lines,
                edit: ExistingEdit::Unchanged,
            });
        }
        let slots = (0..=count).map(|_| Vec::new()).collect();
        Self {
            body_start: mapping.body_start,
            entry_indent: mapping.entry_indent,
            existing,
            key_index,
            removed_keys: Vec::new(),
            slots,
            order: KeyOrderState::new(keys),
        }
    }

    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.key_index.contains_key(key)
    }

    /// Record `key` for removal. The splices leave the entry in place.
    pub(super) fn remove_existing(&mut self, key: &str) -> bool {
        if self.key_index.remove(key).is_none() {
            return false;
        }
        self.removed_keys.push(key.to_string());
        true
    }

    pub(super) fn removed_keys(&self) -> &[String] {
        &self.removed_keys
    }

    /// Upsert a scalar entry. Returns `Some(true)` if modified, `Some(false)`
    /// if skipped, or `None` if an existing scalar needs a `yamlpatch` fallback.
    pub(super) fn upsert_leaf(
        &mut self,
        text: &str,
        key: &str,
        value_text: &str,
        mode: ReplaceMode,
    ) -> Option<bool> {
        let Some(&target) = self.key_index.get(key) else {
            self.insert_leaf(key, value_text.to_string());
            return Some(true);
        };
        match target {
            EntryTarget::Inserted { slot, idx } => {
                if matches!(mode, ReplaceMode::SkipIfPresent) {
                    return Some(false);
                }
                self.slots[slot][idx] =
                    NewEntry::Leaf { key: key.to_string(), value_text: value_text.to_string() };
                Some(true)
            }
            EntryTarget::Existing(idx) => {
                replace_existing_entry(text, &mut self.existing[idx], value_text, mode)
            }
        }
    }

    pub(super) fn navigate_child<'state>(
        &'state mut self,
        text: &str,
        all: &[Line],
        key: &str,
    ) -> Option<ChildTarget<'state>> {
        if let Some(&target) = self.key_index.get(key) {
            return match target {
                EntryTarget::Inserted { slot, idx } => match &mut self.slots[slot][idx] {
                    NewEntry::SubBlock { block, .. } => Some(ChildTarget::New(block)),
                    NewEntry::Leaf { .. } => None,
                },
                EntryTarget::Existing(idx) => {
                    open_existing_child(text, all, &mut self.existing[idx], self.entry_indent)
                }
            };
        }
        let slot = self.order.slot_for(key, self.existing.len());
        let idx = self.slots[slot].len();
        self.key_index.insert(key.to_string(), EntryTarget::Inserted { slot, idx });
        self.slots[slot].push(NewEntry::SubBlock {
            key: key.to_string(),
            block: NewBlock::new(self.entry_indent + 2),
        });
        match &mut self.slots[slot][idx] {
            NewEntry::SubBlock { block, .. } => Some(ChildTarget::New(block)),
            NewEntry::Leaf { .. } => None,
        }
    }

    pub(super) fn push_splices(&self, text: &str, splices: &mut Vec<(Range<usize>, String)>) {
        for (slot_idx, slot) in self.slots.iter().enumerate() {
            if !slot.is_empty() {
                let offset = match slot_idx.checked_sub(1) {
                    Some(prev_idx) => self.existing[prev_idx].removal_end,
                    None => self.body_start,
                };
                splices.push((offset..offset, self.render_slot(slot)));
            }
            if let Some(entry) = self.existing.get(slot_idx) {
                push_entry_splices(text, entry, splices);
            }
        }
    }

    fn insert_leaf(&mut self, key: &str, value_text: String) {
        let slot = self.order.slot_for(key, self.existing.len());
        let idx = self.slots[slot].len();
        self.key_index.insert(key.to_string(), EntryTarget::Inserted { slot, idx });
        self.slots[slot].push(NewEntry::Leaf { key: key.to_string(), value_text });
    }

    fn render_slot(&self, slot: &[NewEntry]) -> String {
        let mut order: Vec<usize> = (0..slot.len()).collect();
        self.order.sort_by_key(&mut order, |&idx| slot[idx].key());
        let spaces = " ".repeat(self.entry_indent);
        let mut out = String::new();
        for idx in order {
            slot[idx].render_into(&spaces, &mut out);
        }
        out
    }
}

pub(super) enum ChildTarget<'state> {
    ExistingBlock(&'state mut BlockMapState),
    ExistingFlow(&'state mut FlowMap),
    New(&'state mut NewBlock),
}

fn replace_existing_entry(
    text: &str,
    entry: &mut ExistingEntry,
    value_text: &str,
    mode: ReplaceMode,
) -> Option<bool> {
    match mode {
        ReplaceMode::SkipIfPresent => Some(false),
        ReplaceMode::ReplaceLine => {
            let line = &text[entry.line_start..entry.line_end];
            let content = line.strip_suffix('\n').unwrap_or(line);
            let indent_len = content.len() - strip_yaml_indent(content).len();
            let colon = indent_len
                + structural_colon_index(&content[indent_len..])
                    .expect("entry line has a delimiter");
            let new_line = format_replaced_line(content, colon, value_text);
            entry.edit = ExistingEdit::Replaced {
                range: entry.line_start..entry.removal_end,
                text: new_line,
            };
            Some(true)
        }
        ReplaceMode::ReplaceScalar => {
            let new_line = format_scalar_replacement(text, entry, value_text)?;
            entry.edit =
                ExistingEdit::Replaced { range: entry.line_start..entry.line_end, text: new_line };
            Some(true)
        }
    }
}

fn format_scalar_replacement(
    text: &str,
    entry: &ExistingEntry,
    value_text: &str,
) -> Option<String> {
    if entry.removal_end != entry.line_end {
        return None;
    }
    let raw_line = &text[entry.line_start..entry.line_end];
    let line_ending = line_ending_of(raw_line);
    let content = &raw_line[..raw_line.len() - line_ending.len()];
    let (prefix, after) = split_key_value_line(content)?;
    if after.is_empty()
        || after.starts_with(['|', '>', '{', '[', '&', '*', '!'])
        || !closes_on_line(after)
    {
        return None;
    }
    if after.starts_with('#') {
        let gap = &content[prefix.len() + 1..content.len() - after.len()];
        return Some(format!("{prefix}: {value_text}{gap}{after}{line_ending}"));
    }
    if let Some(comment_idx) = comment_start(after) {
        let before = &after[..comment_idx];
        let spacing = &before[before.trim_end_matches(YAML_WHITESPACE).len()..];
        let comment = &after[comment_idx..];
        return Some(format!("{prefix}: {value_text}{spacing}{comment}{line_ending}"));
    }
    let trailing_ws = &after[after.trim_end_matches(YAML_WHITESPACE).len()..];
    Some(format!("{prefix}: {value_text}{trailing_ws}{line_ending}"))
}

fn split_key_value_line(content: &str) -> Option<(&str, &str)> {
    let indent_len = content.len() - strip_yaml_indent(content).len();
    let colon = indent_len + structural_colon_index(&content[indent_len..])?;
    Some((&content[..colon], strip_yaml_indent(&content[colon + 1..])))
}

fn line_ending_of(line: &str) -> &'static str {
    if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    }
}

fn open_existing_child<'state>(
    text: &str,
    all: &[Line],
    entry: &'state mut ExistingEntry,
    parent_indent: usize,
) -> Option<ChildTarget<'state>> {
    if matches!(entry.edit, ExistingEdit::Unchanged) {
        if let Some(offset) = inline_value_at(text, entry.line_start) {
            let collection =
                flow::parse(text, offset).filter(|col| col.kind() == flow::Kind::Mapping)?;
            entry.edit =
                ExistingEdit::SubFlow(Box::new(FlowMap::from_collection(text, &collection)));
        } else {
            let key_idx = entry.body_lines.start - 1;
            let end_idx = entry.body_lines.end;
            let child_indent = (entry.body_lines.start..end_idx)
                .find_map(|idx| structural_indent(all[idx].content(text)))
                .unwrap_or(parent_indent + 2);
            let mapping =
                crate::edit::scanning::mapping_at(text, all, key_idx, end_idx, child_indent);
            entry.edit = ExistingEdit::SubBlock(Box::new(BlockMapState::from_mapping(mapping)));
        }
    }
    match &mut entry.edit {
        ExistingEdit::SubBlock(block) => Some(ChildTarget::ExistingBlock(block)),
        ExistingEdit::SubFlow(flow_map) => Some(ChildTarget::ExistingFlow(flow_map)),
        _ => None,
    }
}

fn push_entry_splices(
    text: &str,
    entry: &ExistingEntry,
    splices: &mut Vec<(Range<usize>, String)>,
) {
    match &entry.edit {
        ExistingEdit::Unchanged => {}
        ExistingEdit::Replaced { range, text: replacement } => {
            splices.push((range.clone(), replacement.clone()));
        }
        ExistingEdit::SubBlock(child) => child.push_splices(text, splices),
        ExistingEdit::SubFlow(flow_map) => flow_map.push_splices(splices),
    }
}
