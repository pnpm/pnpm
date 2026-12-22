use super::{
    scanning::{
        Line,
        is_top_level_key,
        line_key,
        strip_yaml_indent,
        structural_indent,
    },
    spacing::{
        ActiveBlockScalar,
        ScalarLine,
    },
};
use std::collections::HashMap;

/// Map each unique column-0 mapping key in `all` to its first line index.
pub(super) fn top_level_keys(text: &str, all: &[Line]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for (idx, line) in all.iter().enumerate() {
        let content = line.content(text);
        if is_top_level_key(content)
            && let Some(key) = line_key(content)
        {
            map.entry(key).or_insert(idx);
        }
    }
    map
}

struct EntryScan {
    entry_indent: usize,
    last_owned: usize,
    scalar: Option<ActiveBlockScalar>,
    saw_outer_comment: bool,
}

impl EntryScan {
    fn new(key_idx: usize, key_content: &str, entry_indent: usize) -> Self {
        Self {
            entry_indent,
            last_owned: key_idx,
            scalar: ActiveBlockScalar::open(entry_indent, key_content),
            saw_outer_comment: false,
        }
    }

    fn visit(&mut self, line_idx: usize, content: &str) {
        if let Some(active) = self.scalar.as_mut() {
            match active.classify(content) {
                ScalarLine::Owned => {
                    self.last_owned = line_idx;
                    return;
                }
                ScalarLine::BlankUnowned => return,
                ScalarLine::Ended => self.scalar = None,
            }
        }
        if let Some(s_indent) = structural_indent(content) {
            self.last_owned = line_idx;
            self.scalar = ActiveBlockScalar::open(s_indent, content);
            self.saw_outer_comment = false;
            return;
        }
        self.visit_comment(line_idx, content);
    }

    fn visit_comment(&mut self, line_idx: usize, content: &str) {
        let trimmed = strip_yaml_indent(content);
        if !trimmed.starts_with('#') {
            return;
        }
        if content.len() - trimmed.len() <= self.entry_indent {
            self.saw_outer_comment = true;
        } else if !self.saw_outer_comment {
            self.last_owned = line_idx;
        }
    }
}

/// Last line within `[key_idx, block_end_idx)` owned by the entry at `key_idx`.
///
/// Tracks block scalar bodies and comments nested deeper than `entry_indent` so
/// `#`-leading content lines inside a removed block scalar or nested under the
/// entry stay in its removal span instead of being absorbed by an earlier block
/// scalar, while sibling and outer comments stay intact.
pub(super) fn last_owned_line(
    text: &str,
    all: &[Line],
    key_idx: usize,
    block_end_idx: usize,
    entry_indent: usize,
) -> usize {
    let mut scan = EntryScan::new(key_idx, all[key_idx].content(text), entry_indent);
    for (line_idx, line) in all[..block_end_idx]
        .iter()
        .enumerate()
        .skip(key_idx + 1)
    {
        scan.visit(line_idx, line.content(text));
    }
    scan.last_owned
}
