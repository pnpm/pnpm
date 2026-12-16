use super::super::{
    Arc,
    HashMap,
    HashSet,
    RecordedChildren,
    TreeCtx,
    lock_recoverable,
};
use crate::resolved_tree::ChildEdge;
use serde_json::Value;

pub(super) struct RawSubgraphNode {
    pub(super) pkg_id: Arc<str>,
    pub(super) edges: Option<Arc<Vec<ChildEdge>>>,
    pub(super) recorded_shadowed: Option<Arc<HashSet<String>>>,
    pub(super) manifest: Option<Arc<Value>>,
    pub(super) owner_shadowed: Option<Arc<HashSet<String>>>,
    pub(super) child_indices: Vec<usize>,
    pub(super) is_complete: bool,
}

pub(super) fn collect_recorded_subgraph(
    ctx: &TreeCtx,
    root_id: &str,
) -> Option<Vec<RawSubgraphNode>> {
    let by_id = lock_recoverable(&ctx.workspace.children.by_id);
    if !by_id.contains_key(root_id) {
        return None;
    }
    let mut index_by_id: HashMap<Arc<str>, usize> = HashMap::default();
    let mut nodes = Vec::new();
    let root_arc = Arc::<str>::from(root_id);
    index_by_id.insert(Arc::clone(&root_arc), 0);
    nodes.push(empty_raw_node(root_arc));
    let mut cursor = 0usize;
    while cursor < nodes.len() {
        expand_raw_node(&by_id, &mut index_by_id, &mut nodes, cursor);
        cursor += 1;
    }
    Some(nodes)
}

fn expand_raw_node(
    by_id: &HashMap<Arc<str>, RecordedChildren>,
    index_by_id: &mut HashMap<Arc<str>, usize>,
    nodes: &mut Vec<RawSubgraphNode>,
    cursor: usize,
) {
    let Some(recorded) = by_id.get(&nodes[cursor].pkg_id) else {
        return;
    };
    let edges = Arc::clone(&recorded.edges);
    nodes[cursor].recorded_shadowed = Some(Arc::clone(&recorded.context.peer_shadowed));
    let mut child_indices = Vec::with_capacity(edges.len());
    for edge in edges.iter() {
        let child_idx = intern_raw_node(index_by_id, nodes, &edge.pkg_id);
        if !child_indices.contains(&child_idx) {
            child_indices.push(child_idx);
        }
    }
    nodes[cursor].edges = Some(edges);
    nodes[cursor].child_indices = child_indices;
}

fn intern_raw_node(
    index_by_id: &mut HashMap<Arc<str>, usize>,
    nodes: &mut Vec<RawSubgraphNode>,
    pkg_id: &Arc<str>,
) -> usize {
    if let Some(&idx) = index_by_id.get(pkg_id) {
        return idx;
    }
    let idx = nodes.len();
    index_by_id.insert(Arc::clone(pkg_id), idx);
    nodes.push(empty_raw_node(Arc::clone(pkg_id)));
    idx
}

fn empty_raw_node(pkg_id: Arc<str>) -> RawSubgraphNode {
    RawSubgraphNode {
        pkg_id,
        edges: None,
        recorded_shadowed: None,
        manifest: None,
        owner_shadowed: None,
        child_indices: Vec::new(),
        is_complete: false,
    }
}

pub(super) fn populate_packages_and_owners(ctx: &TreeCtx, nodes: &mut [RawSubgraphNode]) {
    let mut pkg_flags = Vec::with_capacity(nodes.len());
    {
        let packages = lock_recoverable(&ctx.workspace.tree.packages);
        for node in nodes.iter_mut() {
            match packages.get(&node.pkg_id) {
                Some(pkg) => {
                    node.manifest = pkg
                        .result()
                        .package
                        .manifest
                        .as_ref()
                        .map(Arc::clone);
                    pkg_flags.push((true, pkg.is_leaf));
                }
                None => pkg_flags.push((false, false)),
            }
        }
    }
    let owners = lock_recoverable(&ctx.workspace.children.owner_by_id);
    for (node, (has_pkg, is_leaf)) in nodes.iter_mut().zip(pkg_flags) {
        let owner_entry = owners.get(&node.pkg_id);
        node.owner_shadowed = owner_entry.map(|entry| Arc::clone(&entry.peer_shadowed));
        node.is_complete =
            has_pkg && (is_leaf || (node.edges.is_some() && node.owner_shadowed.is_some()));
    }
}
