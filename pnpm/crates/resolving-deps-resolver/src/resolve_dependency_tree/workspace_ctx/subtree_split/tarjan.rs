use super::{
    alias_mask::AliasMask,
    split_cache::{
        NodeSplitDesc,
        SubtreeSummary,
    },
    subgraph::RawSubgraphNode,
};
use rustc_hash::FxHashSet as HashSet;

struct SubgraphInputs<'graph> {
    nodes: &'graph [RawSubgraphNode],
    descs: &'graph [NodeSplitDesc],
    own_aliases: &'graph [AliasMask],
}

struct TarjanState<'graph> {
    graph: SubgraphInputs<'graph>,
    next_index: usize,
    indices: Vec<Option<usize>>,
    lowlinks: Vec<usize>,
    on_stack: Vec<bool>,
    scc_stack: Vec<usize>,
    summaries: Vec<SubtreeSummary>,
}

pub(super) fn compute_subtree_summaries(
    nodes: &[RawSubgraphNode],
    descs: &[NodeSplitDesc],
    own_aliases: &[AliasMask],
) -> Vec<SubtreeSummary> {
    let count = nodes.len();
    let mut state = TarjanState {
        graph: SubgraphInputs { nodes, descs, own_aliases },
        next_index: 0,
        indices: vec![None; count],
        lowlinks: vec![0; count],
        on_stack: vec![false; count],
        scc_stack: Vec::new(),
        summaries: vec![SubtreeSummary::default(); count],
    };
    for start in 0..count {
        if state.indices[start].is_none() {
            tarjan_visit_iterative(&mut state, start);
        }
    }
    state.summaries
}

fn tarjan_visit_iterative(state: &mut TarjanState<'_>, start: usize) {
    let mut dfs = vec![(start, 0usize)];
    state.init_node(start);
    while let Some((node, edge_pos)) = dfs.pop() {
        let children = &state.graph.nodes[node].child_indices;
        if edge_pos < children.len() {
            dfs.push((node, edge_pos + 1));
            tarjan_step_edge(state, &mut dfs, node, children[edge_pos]);
            continue;
        }
        if let Some((parent, _)) = dfs.last().copied() {
            state.lowlinks[parent] = state.lowlinks[parent].min(state.lowlinks[node]);
        }
        if state.lowlinks[node] == state.indices[node].unwrap_or(usize::MAX) {
            finish_scc(state, node);
        }
    }
}

fn tarjan_step_edge(
    state: &mut TarjanState<'_>,
    dfs: &mut Vec<(usize, usize)>,
    node: usize,
    child: usize,
) {
    if state.indices[child].is_none() {
        state.init_node(child);
        dfs.push((child, 0));
    } else if state.on_stack[child]
        && let Some(child_index) = state.indices[child]
    {
        state.lowlinks[node] = state.lowlinks[node].min(child_index);
    }
}

impl TarjanState<'_> {
    fn init_node(&mut self, node: usize) {
        let index = self.next_index;
        self.next_index += 1;
        self.indices[node] = Some(index);
        self.lowlinks[node] = index;
        self.on_stack[node] = true;
        self.scc_stack.push(node);
    }
}

fn finish_scc(state: &mut TarjanState<'_>, root: usize) {
    let mut component = Vec::new();
    while let Some(member) = state.scc_stack.pop() {
        state.on_stack[member] = false;
        component.push(member);
        if member == root {
            break;
        }
    }
    if component.len() == 1 {
        let node = component[0];
        state.summaries[node] = single_node_summary(state, node);
        return;
    }
    let summary = cyclic_scc_summary(state, &component);
    for member in component {
        state.summaries[member] = summary.clone();
    }
}

fn single_node_summary(state: &TarjanState<'_>, node: usize) -> SubtreeSummary {
    let mut summary = SubtreeSummary::default();
    summary.internal_aliases.or_assign(&state.graph.own_aliases[node]);
    for &child in &state.graph.nodes[node].child_indices {
        if child == node {
            continue;
        }
        summary.fold_node_desc(&state.graph.descs[child]);
        summary.fold_summary(&state.summaries[child]);
    }
    summary
}

fn cyclic_scc_summary(state: &TarjanState<'_>, component: &[usize]) -> SubtreeSummary {
    let in_component: HashSet<usize> = component.iter().copied().collect();
    let mut summary = SubtreeSummary::default();
    for &member in component {
        summary.fold_node_desc(&state.graph.descs[member]);
        summary.internal_aliases.or_assign(&state.graph.own_aliases[member]);
        for &child in &state.graph.nodes[member].child_indices {
            if !in_component.contains(&child) {
                summary.fold_node_desc(&state.graph.descs[child]);
                summary.fold_summary(&state.summaries[child]);
            }
        }
    }
    summary
}
