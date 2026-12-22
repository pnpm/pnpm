use super::{
    TopTarget,
    block_map::{
        ChildTarget,
        ReplaceMode,
    },
    flow_map::FlowMap,
};
use crate::edit::scanning::Line;

/// Outcome of applying one leaf upsert inside an existing top-level target.
pub(super) struct TopApplyOutcome {
    pub(super) result: Option<bool>,
    pub(super) used_trailing_slot: bool,
}

pub(super) fn apply_in_top_target(
    text: &str,
    all: &[Line],
    target: TopTarget<'_>,
    rest: &[&str],
    key: &str,
    value_text: &str,
    mode: ReplaceMode,
) -> TopApplyOutcome {
    let Some((&first, tail)) = rest.split_first() else {
        return apply_top_leaf(text, target, key, value_text, mode);
    };
    match target {
        TopTarget::Flow(flow_map) => TopApplyOutcome {
            result: apply_in_flow_chain(text, flow_map, first, tail, key, value_text, mode),
            used_trailing_slot: false,
        },
        TopTarget::Block(block) => {
            let had_trailing = block.last_slot_nonempty();
            let res = block
                .navigate_child(text, all, first)
                .and_then(|child| apply_in_child(text, all, child, tail, key, value_text, mode));
            TopApplyOutcome {
                result: res,
                used_trailing_slot: !had_trailing && block.last_slot_nonempty(),
            }
        }
    }
}

fn apply_top_leaf(
    text: &str,
    target: TopTarget<'_>,
    key: &str,
    value_text: &str,
    mode: ReplaceMode,
) -> TopApplyOutcome {
    match target {
        TopTarget::Block(block) => {
            let had_trailing = block.last_slot_nonempty();
            let res = block.upsert_leaf(text, key, value_text, mode);
            TopApplyOutcome {
                result: res,
                used_trailing_slot: !had_trailing && block.last_slot_nonempty(),
            }
        }
        TopTarget::Flow(flow_map) => TopApplyOutcome {
            result: Some(upsert_in_flow(flow_map, key, value_text, mode)),
            used_trailing_slot: false,
        },
    }
}

fn apply_in_flow_chain(
    text: &str,
    flow_map: &mut FlowMap,
    first: &str,
    tail: &[&str],
    key: &str,
    value_text: &str,
    mode: ReplaceMode,
) -> Option<bool> {
    let mut child = flow_map.navigate_nested(text, first)?;
    for &seg in tail {
        child = child.navigate_nested(text, seg)?;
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
    for &seg in tail {
        child = match child {
            ChildTarget::ExistingBlock(block) => block.navigate_child(text, all, seg)?,
            ChildTarget::ExistingFlow(flow_map) => {
                ChildTarget::ExistingFlow(flow_map.navigate_nested(text, seg)?)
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
