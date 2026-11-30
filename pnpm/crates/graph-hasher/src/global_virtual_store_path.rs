//! Global-virtual-store directory naming, the GVS hash computation
//! and path formatting.
//!
//! Inputs to a package slot:
//!
//! - Package files come from the resolved source, selected platform variant
//!   and patch. Their identities belong in the graph node's full package ID.
//! - Dependency links and bin targets come from alias-to-child edges, including
//!   resolved peers. A local directory carries its checkout identity and an
//!   external `link:` carries its resolved path through every ancestor.
//! - Project bin paths belong in project shims and the process environment.
//!   A shared shim references the physical store. Nodes that contribute bins
//!   or bundled dependencies identify the shim format in their package ID.
//! - Built packages and their dependents include the build decision, the
//!   engine, and the hash of the project's `sideEffectsCache.key.env`.
//!   Builds excluded from the side-effects cache carry the project identity.
//!   Other builds can reuse output across checkouts even when a script reads
//!   workspace files or tools outside its declared dependency graph.

use crate::{
    HashEncoding,
    dep_state::{
        DepsGraphNode,
        DepsStateCache,
        calc_dep_graph_hash,
    },
    hash_object,
    hash_object_without_sorting,
    object_hasher::{
        digest_hex,
        serialize_str,
    },
};
use serde_json::{
    Value,
    json,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
    },
    path::PathBuf,
};

/// Compute the hex digest that uniquely identifies one snapshot's
/// position in the global virtual store.
///
/// The output is the `hash` segment that
/// [`format_global_virtual_store_path`] places after `<name>/<version>/`.
/// Two snapshots that resolve to the same package contents (identical
/// `fullPkgId`s and identical recursive children) hash to the same
/// value and therefore share one directory under
/// `<store>/links/<name>/<version>/`, which is how pnpm and pacquet
/// avoid re-extracting the same tarball once per peer-context.
///
/// `engine` is the candidate `ENGINE_NAME`-shaped string
/// (`<platform>-<arch>-node<major>`). It is included in the hash
/// payload only when the snapshot transitively requires a build,
/// pure-JS subgraphs hash with `engine = null` so their GVS
/// directories survive Node.js upgrades. The gating is driven by:
///
/// - `build_required_dep_paths`: when `Some`, the fixed set returned by
///   [`crate::build_required_dep_paths`]. `None` disables the gating and
///   forces `include_engine = true`.
///
/// With [`BuildRequired::builds_run`], a snapshot in its `dep_paths`
/// also hashes `built: true`. Its slot holds the built package, which an
/// install renames into place once the build has finished, so it never
/// shares a path with the pristine package that an install not running
/// the build imports. An install under `ignoreScripts` passes `false`.
///
/// A snapshot that hashes its engine also hashes
/// [`BuildRequired::env_hash`] when one is set.
///
/// `project` scopes the slot to one project instead of sharing it
/// across every project in the store.
pub fn calc_graph_node_hash<Key>(
    graph: &HashMap<Key, DepsGraphNode<Key>>,
    cache: &mut DepsStateCache<Key>,
    dep_path: &Key,
    engine: Option<&str>,
    build_required: BuildRequired<'_, Key>,
    project: Option<&str>,
) -> String
where
    Key: Clone + Eq + std::hash::Hash,
{
    let NodeHashFields {
        engine: engine_value,
        built,
        env_hash,
    } = node_hash_fields(dep_path, engine, build_required);
    let deps_hash = calc_dep_graph_hash(graph, cache, dep_path);
    // The object-hash serialization of
    // `{ engine, deps }`, plus `built`, `env` and `project` when they apply, with
    // `sort = false`: keys stay in the order written here, which is the
    // order `hash_object_without_sorting` reads them out of a
    // `preserve_order` `serde_json` map.
    let mut buf = Vec::with_capacity(256);
    buf.extend_from_slice(b"object:");
    let field_count =
        2 + usize::from(built) + usize::from(env_hash.is_some()) + usize::from(project.is_some());
    buf.extend_from_slice(field_count.to_string().as_bytes());
    buf.push(b':');
    serialize_str(&mut buf, "engine");
    buf.push(b':');
    match engine_value {
        Some(engine) => serialize_str(&mut buf, engine),
        None => buf.extend_from_slice(b"Null"),
    }
    buf.push(b',');
    serialize_str(&mut buf, "deps");
    buf.push(b':');
    serialize_str(&mut buf, &deps_hash);
    buf.push(b',');
    if built {
        serialize_str(&mut buf, "built");
        buf.extend_from_slice(b":bool:true,");
    }
    if let Some(env_hash) = env_hash {
        serialize_str(&mut buf, "env");
        buf.push(b':');
        serialize_str(&mut buf, env_hash);
        buf.push(b',');
    }
    if let Some(project) = project {
        serialize_str(&mut buf, "project");
        buf.push(b':');
        serialize_str(&mut buf, project);
        buf.push(b',');
    }
    digest_hex(&buf)
}

/// Which snapshots [`calc_graph_node_hash`] treats as built.
pub struct BuildRequired<'a, Key> {
    /// When `Some`, the set [`crate::build_required_dep_paths`] returns.
    /// `None` disables the gating and includes the engine everywhere.
    pub dep_paths: Option<&'a HashSet<Key>>,
    /// Whether the install runs the builds. `false` under `ignoreScripts`.
    pub builds_run: bool,
    /// See [`crate::CalcDepStateOptions::env_hash`]. Hashed only into the
    /// snapshots that hash their engine.
    pub env_hash: Option<&'a str>,
}

// Implemented by hand: deriving would require `Key: Copy`.
impl<Key> Clone for BuildRequired<'_, Key> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Key> Copy for BuildRequired<'_, Key> {}

/// What a snapshot's hash payload holds besides its dependencies.
struct NodeHashFields<'e> {
    /// `None` hashes `null`.
    engine: Option<&'e str>,
    /// Whether the payload holds `built: true`.
    built: bool,
    /// `None` leaves `env` out of the payload.
    env_hash: Option<&'e str>,
}

fn node_hash_fields<'e, Key>(
    dep_path: &Key,
    engine: Option<&'e str>,
    build_required: BuildRequired<'e, Key>,
) -> NodeHashFields<'e>
where
    Key: Eq + std::hash::Hash,
{
    let gated = build_required.dep_paths.is_some_and(|set| set.contains(dep_path));
    let include_engine = gated || build_required.dep_paths.is_none();
    NodeHashFields {
        engine: engine.filter(|_| include_engine),
        built: gated && build_required.builds_run,
        env_hash: build_required.env_hash.filter(|_| include_engine),
    }
}

/// Compute the GVS hash for a config dependency that has no children
/// at all.
///
/// Unlike [`calc_graph_node_hash`], this doesn't walk a dependency
/// graph; it hashes a single `{ id: full_pkg_id, deps: {} }` node and
/// wraps it in the `{ engine: null, deps }` payload. The env-installer
/// uses it for the platform-specific optional subdeps of a config
/// dependency, which are installed one level deep with no further
/// children of their own.
#[must_use]
pub fn calc_leaf_global_virtual_store_path(full_pkg_id: &str, name: &str, version: &str) -> String {
    let deps_hash = hash_object(&json!({ "id": full_pkg_id, "deps": {} }));
    let payload = json!({ "engine": Value::Null, "deps": deps_hash });
    let hex_digest = hash_object_without_sorting(&payload, HashEncoding::Hex);
    format_global_virtual_store_path(name, version, &hex_digest)
}

/// Compute the GVS hash for a config dependency together with its
/// one-level optional subdeps.
///
/// `subdep_ids` maps each subdep alias to its `full_pkg_id`
/// (`<name>@<version>:<integrity>`). Folding the subdeps into the
/// parent's hash is what keeps a parent pinned to one version from
/// colliding on the same leaf directory when a subdep version changes
/// underneath it, without this, changing a subdep while keeping the
/// parent pinned would silently overwrite the previous sibling
/// symlinks.
#[must_use]
pub fn calc_global_virtual_store_path_with_subdeps(
    full_pkg_id: &str,
    name: &str,
    version: &str,
    subdep_ids: &BTreeMap<String, String>,
) -> String {
    let mut child_hashes = serde_json::Map::new();
    for (alias, child_full_pkg_id) in subdep_ids {
        let child_hash = hash_object(&json!({ "id": child_full_pkg_id, "deps": {} }));
        child_hashes.insert(alias.clone(), Value::String(child_hash));
    }
    let deps_hash = hash_object(&json!({ "id": full_pkg_id, "deps": Value::Object(child_hashes) }));
    let payload = json!({ "engine": Value::Null, "deps": deps_hash });
    let hex_digest = hash_object_without_sorting(&payload, HashEncoding::Hex);
    format_global_virtual_store_path(name, version, &hex_digest)
}

/// Format a global-virtual-store-relative path for a package. The `@/`
/// prefix on unscoped packages keeps every entry in the shared store at
/// the same `<scope>/<name>/<version>/<hash>` depth, so a single
/// `readdir` pass per level can enumerate the store without
/// special-casing the unscoped path layout.
#[must_use]
pub fn format_global_virtual_store_path(name: &str, version: &str, hex_digest: &str) -> String {
    let prefix = if name.starts_with('@') { "" } else { "@/" };
    format!("{prefix}{name}/{version}/{hex_digest}")
}

/// Join `base` with a [`format_global_virtual_store_path`]-shaped
/// relative path.
///
/// A GVS relative path is always formatted with `/` because it doubles
/// as a cross-platform canonical id: it feeds hashing and lockfile
/// comparison. Turning it back into a native path is therefore
/// [`pnpm_fs::push_slash_separated_path`]'s job, whose documentation
/// covers what a `/` left in a Windows path string costs.
#[must_use]
pub fn join_global_virtual_store_path(base: PathBuf, rel: &str) -> PathBuf {
    pnpm_fs::join_slash_separated_path(base, rel)
}

#[cfg(test)]
mod tests;
