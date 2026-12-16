//! The peers declared below a snapshot that nothing binds, which today's
//! `transitivePeerDependencies` lists beside the bound ones.

use super::{
    Graph,
    Sid,
};
use crate::{
    PackageMetadata,
    PkgName,
    next_format::{
        RestoreContext,
        tarjan,
    },
};
use std::{
    cmp::Ordering,
    collections::HashMap,
    sync::Arc,
};

/// Peer names interned to one integer each, so sets of them union cheaply.
type Name = u32;

/// 32 interned peer names packed as one `(chunk_index, bitmask)` entry.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PeerChunk {
    word: u32,
    bits: u32,
}

type SharedPeerSet = Arc<[PeerChunk]>;

impl Graph<'_> {
    /// For every snapshot, the peers it and the packages below it declare
    /// and nothing binds: the snapshot's own unbound peers, and those of its
    /// dependency children and everything below them. A dependency cycle
    /// shares one set.
    ///
    /// Today's `transitivePeerDependencies` of a snapshot lists what comes up
    /// from its children, less its own peers. See [`Self::extend_unbound_below`].
    pub(super) fn unbound_peers(&self, context: RestoreContext<'_>) -> UnboundPeers {
        let mut names = Names::default();
        let order = tarjan::components(
            self.keys.len(),
            |sid| {
                self.children[sid]
                    .iter()
                    .map(|&(_, child)| child)
                    .collect()
            },
            |_| true,
        );
        let mut component_of = vec![0; self.keys.len()];
        for (component_id, component) in order.components.iter().enumerate() {
            for &member in component {
                component_of[member] = component_id;
            }
        }
        let mut components: Vec<Option<SharedPeerSet>> = vec![None; order.components.len()];
        let mut scratch = SetScratch::new(order.components.len());
        for (component_id, component) in order.components.iter().enumerate() {
            components[component_id] = self.component_set(
                component_id,
                component,
                &component_of,
                &components,
                &mut names,
                &mut scratch,
                context,
            );
        }
        UnboundPeers { names, components, component_of }
    }

    /// The unbound peers of one dependency cycle's members and of everything
    /// below them, with the sets of the components below already final.
    #[expect(clippy::too_many_arguments, reason = "private helper sharing scratch buffers")]
    fn component_set(
        &self,
        component_id: usize,
        component: &[Sid],
        component_of: &[usize],
        components: &[Option<SharedPeerSet>],
        names: &mut Names,
        scratch: &mut SetScratch,
        context: RestoreContext<'_>,
    ) -> Option<SharedPeerSet> {
        self.collect_child_sets(component_id, component, component_of, components, scratch);
        scratch.own_names.clear();
        for &member in component {
            self.collect_own_unbound_peers(member, context, names, &mut scratch.own_names);
        }
        if scratch.own_names.is_empty() && scratch.child_sets.is_empty() {
            return None;
        }
        if scratch.child_sets.len() == 1 {
            let only = components[scratch.child_sets[0]].as_ref().expect("non-empty child set");
            if scratch.own_names.iter().all(|&name| contains_peer_name(only, name)) {
                return Some(Arc::clone(only));
            }
        }
        build_merged_set(components, scratch)
    }

    fn collect_child_sets(
        &self,
        component_id: usize,
        component: &[Sid],
        component_of: &[usize],
        components: &[Option<SharedPeerSet>],
        scratch: &mut SetScratch,
    ) {
        scratch.child_sets.clear();
        for &member in component {
            for &(_, child) in &self.children[member] {
                let child_component = component_of[child];
                let unseen = child_component != component_id
                    && components[child_component].is_some()
                    && scratch.seen_component[child_component] != component_id;
                if unseen {
                    scratch.seen_component[child_component] = component_id;
                    scratch.child_sets.push(child_component);
                }
            }
        }
        if scratch.child_sets.len() > 1 {
            scratch.child_sets.sort_unstable_by_key(|&id| {
                Arc::as_ptr(components[id].as_ref().expect("non-empty child set")).cast::<()>()
            });
            scratch.child_sets.dedup_by(|left, right| {
                Arc::ptr_eq(
                    components[*left].as_ref().expect("non-empty child set"),
                    components[*right].as_ref().expect("non-empty child set"),
                )
            });
        }
    }

    /// Appends the unbound peers below `sid`, less the peers `sid` declares
    /// itself: a package's own peers are listed by its dependents, not by the
    /// package. `sid`'s component set holds its own unbound peers and its
    /// children's, and the former are all declared, so the difference is the
    /// children's.
    pub(super) fn extend_unbound_below(
        &self,
        sid: Sid,
        unbound: &UnboundPeers,
        context: RestoreContext<'_>,
        out: &mut Vec<String>,
    ) {
        let Some(chunks) = unbound.for_sid(sid) else {
            return;
        };
        let declared = self
            .metadata(sid, context)
            .and_then(|metadata| metadata.peer_dependencies.as_ref());
        for name in iter_peer_names(chunks) {
            let text = unbound.names.text(name);
            if !declared.is_some_and(|declared| declared.contains_key(text)) {
                out.push(text.to_owned());
            }
        }
    }

    fn metadata<'c>(&self, sid: Sid, context: RestoreContext<'c>) -> Option<&'c PackageMetadata> {
        context.packages.and_then(|packages| packages.get(self.keys[sid]))
    }

    /// Interns the peers the package declares that the snapshot neither binds
    /// nor installs as a dependency of its own, optional ones included.
    fn collect_own_unbound_peers(
        &self,
        sid: Sid,
        context: RestoreContext<'_>,
        names: &mut Names,
        out: &mut Vec<Name>,
    ) {
        let Some(declared) = self
            .metadata(sid, context)
            .and_then(|metadata| metadata.peer_dependencies.as_ref())
        else {
            return;
        };
        let entry = self.entries[sid];
        let satisfied = |name: &str| {
            let Ok(name) = PkgName::parse(name) else { return false };
            [&entry.peer_dependencies, &entry.dependencies, &entry.optional_dependencies]
                .into_iter()
                .flatten()
                .any(|map| map.contains_key(&name))
        };
        for name in declared.keys() {
            if !satisfied(name) {
                out.push(names.intern(name));
            }
        }
    }
}

fn build_merged_set(
    components: &[Option<SharedPeerSet>],
    scratch: &mut SetScratch,
) -> Option<SharedPeerSet> {
    chunks_from_names(&mut scratch.own_names, &mut scratch.own_chunks);
    let mut children = scratch.child_sets
        .iter()
        .map(|&id| {
            components[id]
                .as_ref()
                .expect("non-empty child set")
                .as_ref()
        });
    if scratch.own_chunks.is_empty() {
        let first = children.next()?;
        scratch.merged.clear();
        scratch.merged.extend_from_slice(first);
    } else {
        std::mem::swap(&mut scratch.merged, &mut scratch.own_chunks);
    }
    for child in children {
        merge_chunks(&scratch.merged, child, &mut scratch.next);
        std::mem::swap(&mut scratch.merged, &mut scratch.next);
    }
    if let Some(existing) = scratch.child_sets
        .iter()
        .find_map(|&id| {
            let candidate = components[id].as_ref().expect("non-empty child set");
            (candidate.as_ref() == scratch.merged.as_slice()).then(|| Arc::clone(candidate))
        })
    {
        return Some(existing);
    }
    Some(Arc::from(scratch.merged.as_slice()))
}

struct SetScratch {
    own_names: Vec<Name>,
    own_chunks: Vec<PeerChunk>,
    merged: Vec<PeerChunk>,
    next: Vec<PeerChunk>,
    seen_component: Vec<usize>,
    child_sets: Vec<usize>,
}

impl SetScratch {
    fn new(component_count: usize) -> Self {
        Self {
            own_names: Vec::new(),
            own_chunks: Vec::new(),
            merged: Vec::new(),
            next: Vec::new(),
            seen_component: vec![usize::MAX; component_count],
            child_sets: Vec::new(),
        }
    }
}

fn iter_peer_names(chunks: &[PeerChunk]) -> impl Iterator<Item = Name> + '_ {
    chunks
        .iter()
        .flat_map(|&chunk| {
            let mut bits = chunk.bits;
            std::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let bit = bits.trailing_zeros();
                bits &= bits - 1;
                Some((chunk.word << 5) | bit)
            })
        })
}

fn contains_peer_name(chunks: &[PeerChunk], name: Name) -> bool {
    let word = name >> 5;
    let mask = 1u32 << (name & 31);
    chunks
        .binary_search_by_key(&word, |chunk| chunk.word)
        .is_ok_and(|idx| (chunks[idx].bits & mask) != 0)
}

fn chunks_from_names(names: &mut [Name], out: &mut Vec<PeerChunk>) {
    out.clear();
    if names.is_empty() {
        return;
    }
    names.sort_unstable();
    for &name in names.iter() {
        let word = name >> 5;
        let mask = 1u32 << (name & 31);
        match out.last_mut() {
            Some(last) if last.word == word => last.bits |= mask,
            _ => out.push(PeerChunk { word, bits: mask }),
        }
    }
}

fn merge_chunks(left: &[PeerChunk], right: &[PeerChunk], out: &mut Vec<PeerChunk>) {
    out.clear();
    let (mut left_idx, mut right_idx) = (0, 0);
    while left_idx < left.len() && right_idx < right.len() {
        match left[left_idx].word.cmp(&right[right_idx].word) {
            Ordering::Less => {
                out.push(left[left_idx]);
                left_idx += 1;
            }
            Ordering::Greater => {
                out.push(right[right_idx]);
                right_idx += 1;
            }
            Ordering::Equal => {
                out.push(PeerChunk {
                    word: left[left_idx].word,
                    bits: left[left_idx].bits | right[right_idx].bits,
                });
                left_idx += 1;
                right_idx += 1;
            }
        }
    }
    out.extend_from_slice(&left[left_idx..]);
    out.extend_from_slice(&right[right_idx..]);
}

/// Every snapshot's unbound peers, shared per SCC component by interned name.
pub(super) struct UnboundPeers {
    names: Names,
    components: Vec<Option<SharedPeerSet>>,
    component_of: Vec<usize>,
}

impl UnboundPeers {
    fn for_sid(&self, sid: Sid) -> Option<&[PeerChunk]> {
        self.components[self.component_of[sid]].as_deref()
    }
}

#[derive(Default)]
struct Names {
    ids: HashMap<String, Name>,
    texts: Vec<String>,
}

impl Names {
    fn intern(&mut self, name: &str) -> Name {
        if let Some(&id) = self.ids.get(name) {
            return id;
        }
        let id = Name::try_from(self.texts.len()).expect("fewer peer names than u32::MAX");
        let owned = name.to_owned();
        self.ids.insert(owned.clone(), id);
        self.texts.push(owned);
        id
    }

    fn text(&self, name: Name) -> &str {
        &self.texts[name as usize]
    }
}

#[cfg(test)]
mod tests;
