pub(super) mod apply;
pub(super) mod block_map;
pub(super) mod flow_map;
pub(super) mod key_order;
pub(super) mod new_block;

pub(crate) use block_map::ReplaceMode as BatchReplaceMode;

use self::{
    apply::apply_in_top_target,
    block_map::{
        BlockMapState,
        ReplaceMode,
    },
    flow_map::FlowMap,
    new_block::NewBlock,
};
use super::{
    entry_scan::top_level_keys,
    inline_value::inline_value_at,
    insert_top_level_block,
    mapping::replace_values_batch,
    remove_mapping_entries,
    scanning::{
        Line,
        TopLevelSpan,
        block_end,
        child_indent,
        lines,
        mapping_at,
        top_level_span_at,
    },
    spacing::separator_run_start,
};
use crate::{
    flow,
    model::Manifest,
    render,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    ops::Range,
};

enum TopBlockAction {
    Block(BlockMapState),
    Flow(FlowMap),
    Removed(TopLevelSpan),
}

enum TopTarget<'state> {
    Block(&'state mut BlockMapState),
    Flow(&'state mut FlowMap),
}

#[derive(Default)]
struct CreatedBlocks {
    blocks: Vec<(String, NewBlock)>,
    index: HashMap<String, usize>,
}

impl CreatedBlocks {
    fn get(&self, key: &str) -> Option<&NewBlock> {
        self.index
            .get(key)
            .map(|&idx| &self.blocks[idx].1)
    }

    fn get_or_insert(&mut self, key: &str) -> &mut NewBlock {
        if let Some(&idx) = self.index.get(key) {
            return &mut self.blocks[idx].1;
        }
        let idx = self.blocks.len();
        self.index.insert(key.to_string(), idx);
        self.blocks.push((key.to_string(), NewBlock::new(2)));
        &mut self.blocks[idx].1
    }
}

enum NestedDocCache {
    Unloaded,
    Invalid,
    Parsed(serde_json::Value),
}

/// Batched single-scan manifest editor that accumulates mapping insertions,
/// replacements, and removals in memory and applies them in [`Self::finish`].
pub(crate) struct ManifestBatch {
    original: String,
    all: Vec<Line>,
    top_keys: HashMap<String, usize>,
    touched_top: HashMap<String, TopBlockAction>,
    created_top: CreatedBlocks,
    removed_entries: BTreeMap<String, Vec<String>>,
    nested_doc: NestedDocCache,
    allow_builds_emptied: bool,
    trailing_before_empty: bool,
}

impl ManifestBatch {
    pub(crate) fn new(manifest: &mut Manifest) -> Self {
        let original = manifest.document.take_text();
        let all = lines(&original);
        let top_keys = top_level_keys(&original, &all);
        Self {
            original,
            all,
            top_keys,
            touched_top: HashMap::new(),
            created_top: CreatedBlocks::default(),
            removed_entries: BTreeMap::new(),
            nested_doc: NestedDocCache::Unloaded,
            allow_builds_emptied: false,
            trailing_before_empty: false,
        }
    }

    pub(crate) fn top_mapping_contains(&mut self, block: &str, key: &str) -> bool {
        if let Some(created) = self.created_top.get(block) {
            return created.contains_key(key);
        }
        match self.open_top(block) {
            Some(TopTarget::Block(block_map)) => block_map.contains_key(key),
            Some(TopTarget::Flow(flow_map)) => flow_map.contains_key(key),
            None => false,
        }
    }

    /// Upsert `key: value_text` at `path`. Returns `Some(changed)` when applied
    /// or skipped, or `None` when an existing scalar requires `yamlpatch`.
    pub(crate) fn upsert_leaf(
        &mut self,
        path: &[&str],
        key: &str,
        value_text: &str,
        mode: ReplaceMode,
    ) -> Option<bool> {
        let Some((&top, rest)) = path.split_first() else {
            return Some(false);
        };
        if !self.top_keys.contains_key(top) {
            let mut block = self.created_top.get_or_insert(top);
            for &seg in rest {
                let Some(child) = block.get_or_create_subblock(seg) else {
                    return Some(false);
                };
                block = child;
            }
            return Some(block.upsert_leaf_with_mode(key, value_text.to_string(), mode));
        }
        let was_emptied = self.allow_builds_emptied;
        let target =
            open_top(&self.original, &self.all, &self.top_keys, &mut self.touched_top, top)?;
        let outcome =
            apply_in_top_target(&self.original, &self.all, target, rest, key, value_text, mode);
        if outcome.used_trailing_slot && !was_emptied {
            self.trailing_before_empty = true;
        }
        outcome.result
    }

    pub(crate) fn set_nested_entry(
        &mut self,
        path: &[&str],
        key: &str,
        value_text: &str,
        value_json: &serde_json::Value,
    ) -> bool {
        if self.recorded_nested_value(path, key).as_ref() == Some(value_json) {
            return false;
        }
        let changed =
            self.upsert_leaf(path, key, value_text, ReplaceMode::ReplaceLine).unwrap_or(false);
        if changed {
            self.update_nested_cache(path, key, value_json.clone());
        }
        changed
    }

    /// Remove `key` from the top-level mapping `block`. Entries of a block-style
    /// mapping are removed after every upsert, so a batch must not upsert a key
    /// it removes.
    pub(crate) fn remove_from_top_block(&mut self, block: &str, key: &str) -> bool {
        match self.open_top(block) {
            Some(TopTarget::Block(block_map)) => {
                if !block_map.contains_key(key) {
                    return false;
                }
            }
            Some(TopTarget::Flow(flow_map)) => return flow_map.remove(key),
            None => return false,
        }
        self.removed_entries
            .entry(block.to_string())
            .or_default()
            .push(key.to_string());
        true
    }

    pub(crate) fn remove_whole_top_block(&mut self, block: &str) {
        if block == "allowBuilds" {
            self.allow_builds_emptied = true;
        }
        self.removed_entries.remove(block);
        if let Some(&key_idx) = self.top_keys.get(block) {
            let span = top_level_span_at(&self.original, &self.all, key_idx);
            self.touched_top.insert(block.to_string(), TopBlockAction::Removed(span));
        }
    }

    pub(crate) fn finish(
        self,
        manifest: &mut Manifest,
        fallbacks: &[(Vec<String>, String, String)],
    ) -> Result<(), Box<yamlpatch::Error>> {
        let mut text = self.build_spliced_text();
        for (block, keys) in &self.removed_entries {
            text = remove_mapping_entries(&text, &[block], keys);
        }
        manifest.document.set_text(text);
        for (key, new_block) in self.created_top.blocks {
            let mut block_text = format!("{key}:\n");
            new_block.render_into(&mut block_text);
            let new_text = insert_top_level_block(manifest, &key, &block_text);
            manifest.document.set_text(new_text);
            manifest.document.keys = render::target_order(&manifest.document.keys, &[key]);
        }
        if !fallbacks.is_empty() {
            let updated = replace_values_batch(manifest.document.text(), fallbacks)?;
            manifest.document.set_text(updated);
        }
        Ok(())
    }

    fn open_top(&mut self, key: &str) -> Option<TopTarget<'_>> {
        open_top(&self.original, &self.all, &self.top_keys, &mut self.touched_top, key)
    }

    fn recorded_nested_value(&mut self, path: &[&str], key: &str) -> Option<serde_json::Value> {
        if matches!(self.nested_doc, NestedDocCache::Unloaded) {
            self.nested_doc = match serde_saphyr::from_str::<serde_json::Value>(&self.original) {
                Ok(value) => NestedDocCache::Parsed(value),
                Err(_) => NestedDocCache::Invalid,
            };
        }
        let NestedDocCache::Parsed(root) = &self.nested_doc else {
            return None;
        };
        path.iter()
            .chain(std::iter::once(&key))
            .try_fold(root, |value, name| value.get(name))
            .cloned()
    }

    fn update_nested_cache(&mut self, path: &[&str], key: &str, value: serde_json::Value) {
        let root = match &mut self.nested_doc {
            NestedDocCache::Unloaded => return,
            NestedDocCache::Invalid => {
                self.nested_doc =
                    NestedDocCache::Parsed(serde_json::Value::Object(serde_json::Map::new()));
                let NestedDocCache::Parsed(root) = &mut self.nested_doc else {
                    return;
                };
                root
            }
            NestedDocCache::Parsed(root) => root,
        };
        if root.is_null() {
            *root = serde_json::Value::Object(serde_json::Map::new());
        }
        let mut cursor = root;
        for &seg in path {
            let Some(obj) = cursor.as_object_mut() else {
                return;
            };
            cursor = obj
                .entry(seg)
                .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        }
        if let Some(obj) = cursor.as_object_mut() {
            obj.insert(key.to_string(), value);
        }
    }

    fn build_spliced_text(&self) -> String {
        let bounds = self.allow_builds_removal_bounds();
        let mut splices = Vec::new();
        for (key, action) in &self.touched_top {
            match action {
                TopBlockAction::Block(block) => {
                    let (override_offset, clamp_end) = bounds.block_limits(key);
                    block.push_splices(&self.original, &mut splices, override_offset, clamp_end);
                }
                TopBlockAction::Flow(flow_map) => {
                    flow_map.push_splices(&mut splices);
                }
                TopBlockAction::Removed(span) => {
                    let start =
                        if key == "allowBuilds" { bounds.ab_start } else { span.key_line_start };
                    splices.push((start..span.block_end, String::new()));
                }
            }
        }
        apply_splices(&self.original, splices)
    }

    fn allow_builds_removal_bounds(&self) -> AllowBuildsRemovalBounds {
        let Some(TopBlockAction::Removed(ab_span)) = self.touched_top.get("allowBuilds") else {
            return AllowBuildsRemovalBounds { ab_start: 0, trailing: None, clamp: None };
        };
        if ab_span.block_end != self.original.len() {
            return AllowBuildsRemovalBounds {
                ab_start: ab_span.key_line_start,
                trailing: None,
                clamp: None,
            };
        }
        let sep_start = separator_run_start(&self.original, ab_span.key_line_start);
        if sep_start == ab_span.key_line_start || self.trailing_before_empty {
            return AllowBuildsRemovalBounds {
                ab_start: ab_span.key_line_start,
                trailing: None,
                clamp: None,
            };
        }
        let preceding = self.touched_top
            .iter()
            .find_map(|(key, action)| {
                let TopBlockAction::Block(block) = action else {
                    return None;
                };
                (block.last_block_end() == Some(ab_span.key_line_start)).then(|| {
                    (key.clone(), block.last_slot_nonempty())
                })
            });
        let clamp = preceding
            .as_ref()
            .map(|(key, _)| (key.clone(), sep_start));
        let trailing = preceding.and_then(|(key, nonempty)| nonempty.then_some((key, sep_start)));
        AllowBuildsRemovalBounds { ab_start: sep_start, trailing, clamp }
    }
}

struct AllowBuildsRemovalBounds {
    ab_start: usize,
    trailing: Option<(String, usize)>,
    clamp: Option<(String, usize)>,
}

impl AllowBuildsRemovalBounds {
    fn block_limits(&self, key: &str) -> (Option<usize>, Option<usize>) {
        let override_offset = self.trailing
            .as_ref()
            .filter(|(target_key, _)| target_key == key)
            .map(|(_, offset)| *offset);
        let clamp_end = self.clamp
            .as_ref()
            .filter(|(target_key, _)| target_key == key)
            .map(|(_, limit)| *limit);
        (override_offset, clamp_end)
    }
}

fn open_top<'state>(
    original: &str,
    all: &[Line],
    top_keys: &HashMap<String, usize>,
    touched_top: &'state mut HashMap<String, TopBlockAction>,
    key: &str,
) -> Option<TopTarget<'state>> {
    if !touched_top.contains_key(key) {
        let &key_idx = top_keys.get(key)?;
        let action = open_top_action(original, all, key_idx)?;
        touched_top.insert(key.to_string(), action);
    }
    match touched_top.get_mut(key)? {
        TopBlockAction::Block(block) => Some(TopTarget::Block(block)),
        TopBlockAction::Flow(flow_map) => Some(TopTarget::Flow(flow_map)),
        TopBlockAction::Removed(_) => None,
    }
}

fn open_top_action(text: &str, all: &[Line], key_idx: usize) -> Option<TopBlockAction> {
    if let Some(offset) = inline_value_at(text, all[key_idx].start) {
        let collection = flow::parse(text, offset).filter(|col| col.kind() == flow::Kind::Mapping)?;
        return Some(TopBlockAction::Flow(FlowMap::from_collection(text, &collection)));
    }
    let end_idx = block_end(text, all, key_idx, all.len(), 0);
    let indent = child_indent(text, all, key_idx, end_idx, 0);
    let mapping = mapping_at(text, all, key_idx, end_idx, indent);
    Some(TopBlockAction::Block(BlockMapState::from_mapping(mapping)))
}

pub(super) fn apply_splices(original: &str, mut splices: Vec<(Range<usize>, String)>) -> String {
    if splices.is_empty() {
        return original.to_string();
    }
    splices.sort_by_key(|(range, _)| (range.start, range.end));
    let extra: usize = splices
        .iter()
        .map(|(_, text)| text.len())
        .sum();
    let mut out = String::with_capacity(original.len() + extra);
    let mut cursor = 0;
    for (range, replacement) in splices {
        assert!(range.start >= cursor, "overlapping splices in ManifestBatch");
        out.push_str(&original[cursor..range.start]);
        if range.start == range.end
            && range.start == original.len()
            && !replacement.is_empty()
            && !out.is_empty()
            && !out.ends_with('\n')
        {
            out.push('\n');
        }
        out.push_str(&replacement);
        cursor = range.end;
    }
    out.push_str(&original[cursor..]);
    out
}
