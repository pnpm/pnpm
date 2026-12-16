use std::{
    collections::HashMap,
    ops::Range,
};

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
        Line,
        Mapping,
        YAML_WHITESPACE,
        comment_start,
        mapping::format_replaced_line,
        scanning::{
            closes_on_line,
            inline_value_on_line,
        },
        strip_yaml_indent,
        structural_colon_index,
        structural_indent,
    },
    flow,
};

#[derive(Clone, Copy)]
pub(crate) enum ReplaceMode {
    SkipIfPresent,
    ReplaceLine,
    ReplaceScalar,
}

#[derive(Clone, Copy)]
pub(super) enum InsertionAnchor {
    RemovalEnd,
    BlockEnd,
}

#[derive(Clone, Copy)]
enum EntryTarget {
    Existing(usize),
    Inserted { slot: usize, idx: usize },
}

pub(super) enum ExistingEdit {
    Unchanged,
    Replaced { range: Range<usize>, text: String },
    Removed,
    SubBlock(Box<BlockMapState>),
    SubFlow(Box<FlowMap>),
}

pub(super) struct ExistingEntry {
    pub(super) line_start: usize,
    pub(super) line_end: usize,
    pub(super) block_end: usize,
    pub(super) removal_end: usize,
    pub(super) body_lines: Range<usize>,
    pub(super) edit: ExistingEdit,
}

/// Batched edit state for an existing block-style YAML mapping.
pub(super) struct BlockMapState {
    body_start: usize,
    entry_indent: usize,
    anchor: InsertionAnchor,
    existing: Vec<ExistingEntry>,
    key_index: HashMap<String, EntryTarget>,
    slots: Vec<Vec<NewEntry>>,
    order: KeyOrderState,
}

impl BlockMapState {
    pub(super) fn from_mapping(mapping: Mapping, anchor: InsertionAnchor) -> Self {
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
                block_end: entry.block_end,
                removal_end: entry.removal.end,
                body_lines: entry.body_lines,
                edit: ExistingEdit::Unchanged,
            });
        }
        let slots = (0..=count).map(|_| Vec::new()).collect();
        Self {
            body_start: mapping.body_start,
            entry_indent: mapping.entry_indent,
            anchor,
            existing,
            key_index,
            slots,
            order: KeyOrderState::new(keys),
        }
    }

    pub(super) fn contains_key(&self, key: &str) -> bool {
        self.key_index.contains_key(key)
    }

    pub(super) fn last_block_end(&self) -> Option<usize> {
        self.existing.last().map(|entry| entry.block_end)
    }

    pub(super) fn last_slot_nonempty(&self) -> bool {
        self.slots
            .last()
            .is_some_and(|slot| !slot.is_empty())
    }

    pub(super) fn remove_existing(&mut self, key: &str) -> bool {
        let Some(EntryTarget::Existing(idx)) = self.key_index.remove(key) else {
            return false;
        };
        self.existing[idx].edit = ExistingEdit::Removed;
        true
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
        child_anchor: InsertionAnchor,
    ) -> Option<ChildTarget<'state>> {
        if let Some(&target) = self.key_index.get(key) {
            return match target {
                EntryTarget::Inserted { slot, idx } => match &mut self.slots[slot][idx] {
                    NewEntry::SubBlock { block, .. } => Some(ChildTarget::New(block)),
                    NewEntry::Leaf { .. } => None,
                },
                EntryTarget::Existing(idx) => open_existing_child(
                    text,
                    all,
                    &mut self.existing[idx],
                    self.entry_indent,
                    child_anchor,
                ),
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

    pub(super) fn push_splices(
        &self,
        text: &str,
        splices: &mut Vec<(Range<usize>, String)>,
        trailing_offset_override: Option<usize>,
    ) {
        for (slot_idx, slot) in self.slots.iter().enumerate() {
            if !slot.is_empty() {
                let mut offset = self.slot_offset(slot_idx);
                if slot_idx == self.existing.len()
                    && let Some(overridden) = trailing_offset_override
                {
                    offset = overridden;
                }
                let rendered = self.render_slot(text, offset, slot);
                splices.push((offset..offset, rendered));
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

    fn slot_offset(&self, slot_idx: usize) -> usize {
        if slot_idx == 0 {
            return self.body_start;
        }
        let prev = &self.existing[slot_idx - 1];
        match self.anchor {
            InsertionAnchor::RemovalEnd => prev.removal_end,
            InsertionAnchor::BlockEnd => prev.block_end,
        }
    }

    fn render_slot(&self, text: &str, offset: usize, slot: &[NewEntry]) -> String {
        let mut order: Vec<usize> = (0..slot.len()).collect();
        self.order.sort_by_key(&mut order, |&idx| slot[idx].key());
        let spaces = " ".repeat(self.entry_indent);
        let mut out = String::new();
        if offset == text.len() && !text.is_empty() && !text.ends_with('\n') {
            out.push('\n');
        }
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
            let span_end = entry.block_end.max(entry.line_end);
            entry.edit =
                ExistingEdit::Replaced { range: entry.line_start..span_end, text: new_line };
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
    child_anchor: InsertionAnchor,
) -> Option<ChildTarget<'state>> {
    if matches!(entry.edit, ExistingEdit::Unchanged) {
        if let Some(offset) = inline_value_on_line(text, entry.line_start) {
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
            entry.edit = ExistingEdit::SubBlock(Box::new(BlockMapState::from_mapping(
                mapping,
                child_anchor,
            )));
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
        ExistingEdit::Replaced { range, text: replacement } => {
            splices.push((range.clone(), replacement.clone()));
        }
        ExistingEdit::Removed => {
            splices.push((entry.line_start..entry.block_end, String::new()));
        }
        ExistingEdit::SubBlock(child) => child.push_splices(text, splices, None),
        ExistingEdit::SubFlow(flow_map) if flow_map.is_dirty() => {
            splices.push((flow_map.span().clone(), flow_map.render()));
        }
        ExistingEdit::Unchanged | ExistingEdit::SubFlow(_) => {}
    }
}
