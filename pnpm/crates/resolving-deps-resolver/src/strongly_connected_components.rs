use pnpm_strongly_connected_components::StronglyConnectedComponents;
use rustc_hash::FxHashMap as HashMap;
use std::{
    convert::Infallible,
    hash::Hash,
};

/// The strongly connected components of a graph, each after every component
/// it has an edge to, and the component of each node.
pub(crate) type Components<Node> = (Vec<Vec<Node>>, HashMap<Node, usize>);

/// The [`Components`] of the graph `neighbors` draws over `nodes`.
/// `neighbors` names members of `nodes` only.
pub(crate) fn components_of<Node>(
    nodes: &[Node],
    neighbors: impl Fn(&Node) -> Vec<Node>,
) -> Components<Node>
where
    Node: Clone + Eq + Hash,
{
    let Ok(found) = try_components_of(nodes, |node| Ok::<_, Infallible>(neighbors(node)));
    found
}

/// [`components_of`] for a `neighbors` that can fail. The first error it
/// returns ends the work before any component is computed, and is returned.
pub(crate) fn try_components_of<Node, Error>(
    nodes: &[Node],
    mut neighbors: impl FnMut(&Node) -> Result<Vec<Node>, Error>,
) -> Result<Components<Node>, Error>
where
    Node: Clone + Eq + Hash,
{
    let mut index_of: HashMap<Node, usize> = HashMap::default();
    let mut distinct: Vec<&Node> = Vec::new();
    for node in nodes {
        index_of
            .entry(node.clone())
            .or_insert_with(|| {
                distinct.push(node);
                distinct.len() - 1
            });
    }
    let adjacency: Vec<Vec<usize>> = distinct
        .iter()
        .map(|node| {
            neighbors(node)
                .map(|next| {
                    next.iter()
                        .map(|next| index_of[next])
                        .collect()
                })
        })
        .collect::<Result<_, _>>()?;
    let found = StronglyConnectedComponents::compute(&adjacency, &vec![false; adjacency.len()]);
    let components = found
        .components()
        .iter()
        .map(|members| {
            members
                .iter()
                .map(|&member| distinct[member].clone())
                .collect()
        })
        .collect();
    let component_of = distinct
        .iter()
        .zip(found.component_ids())
        .map(|(node, &component)| ((*node).clone(), component))
        .collect();
    Ok((components, component_of))
}
