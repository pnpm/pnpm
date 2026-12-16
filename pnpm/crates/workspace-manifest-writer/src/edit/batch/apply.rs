use super::{
    TopTarget,
    block_map::{
        ChildTarget,
        InsertionAnchor,
        ReplaceMode,
    },
    flow_map::FlowMap,
};
use crate::edit::Line;

pub(super) fn apply_in_top_target(
    text: &str,
    all: &[Line],
    target: TopTarget<'_>,
    rest: &[&str],
    key: &str,
    value_text: &str,
    mode: ReplaceMode,
) -> (Option<bool>, bool) {
    let Some((&first, tail)) = rest.split_first() else {
        return apply_top_leaf(text, target, key, value_text, mode);
    };
    match target {
        TopTarget::Flow(flow_map) => {
            (apply_in_flow_chain(flow_map, first, tail, key, value_text, mode), false)
        }
        TopTarget::Block(block) => {
            let had_trailing = block.last_slot_nonempty();
            let child_anchor = if tail.is_empty() {
                InsertionAnchor::RemovalEnd
            } else {
                InsertionAnchor::BlockEnd
            };
            let res = block
                .navigate_child(text, all, first, child_anchor)
                .and_then(|child| apply_in_child(text, all, child, tail, key, value_text, mode));
            (res, !had_trailing && block.last_slot_nonempty())
        }
    }
}

fn apply_top_leaf(
    text: &str,
    target: TopTarget<'_>,
    key: &str,
    value_text: &str,
    mode: ReplaceMode,
) -> (Option<bool>, bool) {
    match target {
        TopTarget::Block(block) => {
            let had_trailing = block.last_slot_nonempty();
            let res = block.upsert_leaf(text, key, value_text, mode);
            (res, !had_trailing && block.last_slot_nonempty())
        }
        TopTarget::Flow(flow_map) => (Some(upsert_in_flow(flow_map, key, value_text, mode)), false),
    }
}

fn apply_in_flow_chain(
    flow_map: &mut FlowMap,
    first: &str,
    tail: &[&str],
    key: &str,
    value_text: &str,
    mode: ReplaceMode,
) -> Option<bool> {
    let mut child = flow_map.navigate_nested(first)?;
    for &seg in tail {
        child = child.navigate_nested(seg)?;
    }
    Some(upsert_in_flow(child, key, value_text, mode))
}

fn apply_in_child(
    text: &str,
    all: &[Line],
    mut child: ChildTarget<'_>,
    tail: &[&str],
    key: &str,
    value_text: &str,
    mode: ReplaceMode,
) -> Option<bool> {
    for (idx, &seg) in tail.iter().enumerate() {
        let next_anchor = if idx + 1 == tail.len() {
            InsertionAnchor::RemovalEnd
        } else {
            InsertionAnchor::BlockEnd
        };
        child = match child {
            ChildTarget::ExistingBlock(block) => block.navigate_child(text, all, seg, next_anchor)?,
            ChildTarget::ExistingFlow(flow_map) => {
                ChildTarget::ExistingFlow(flow_map.navigate_nested(seg)?)
            }
            ChildTarget::New(block) => ChildTarget::New(block.get_or_create_subblock(seg)?),
        };
    }
    match child {
        ChildTarget::ExistingBlock(block) => block.upsert_leaf(text, key, value_text, mode),
        ChildTarget::ExistingFlow(flow_map) => {
            Some(upsert_in_flow(flow_map, key, value_text, mode))
        }
        ChildTarget::New(block) => {
            Some(block.upsert_leaf_with_mode(key, value_text.to_string(), mode))
        }
    }
}

fn upsert_in_flow(flow_map: &mut FlowMap, key: &str, value_text: &str, mode: ReplaceMode) -> bool {
    if matches!(mode, ReplaceMode::SkipIfPresent) && flow_map.contains_key(key) {
        return false;
    }
    flow_map.upsert_scalar(key, value_text);
    true
}
