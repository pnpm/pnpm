//! Object hashing (wrapping the algorithm of npm's `object-hash`
//! library) and the dep-graph hasher.
//!
//! The cache key used by the side-effects cache is **on disk and
//! shared with pnpm**, so the hash output must be byte-for-byte
//! identical to what pnpm produces. The `object-hash` library uses a
//! specific recursive bytestream format under the hood
//! (`object:<N>:<key>:<value>,...` with sorted keys, `string:<utf16_len>:<value>`,
//! etc.), pacquet replicates that format here.
//!
//! Reference (object-hash@3.0.0):
//! - <https://github.com/puleos/object-hash/blob/v3.0.0/index.js>

pub(crate) use pnpm_process as process;

pub use dep_state::{
    CalcDepStateOptions,
    DEPENDENCY_SIDE_EFFECTS_INPUT_KEY_PREFIX,
    DepsGraphNode,
    DepsStateCache,
    SIDE_EFFECTS_FORMAT_KEY,
    build_required_dep_paths,
    calc_dep_state,
    calc_dep_state_input_key,
};
pub use engine_name::{
    detect_node_major,
    detect_node_version,
    engine_name,
    engine_name_without_node,
    host_arch,
    host_libc,
    host_platform,
};
pub use env_hash::calc_env_hash;
pub use global_virtual_store_path::{
    BuildRequired,
    calc_global_virtual_store_path_with_subdeps,
    calc_graph_node_hash,
    calc_leaf_global_virtual_store_path,
    format_global_virtual_store_path,
    join_global_virtual_store_path,
};
pub use object_hasher::{
    hash_object,
    hash_object_nullable_with_prefix,
    hash_object_with_encoding,
    hash_object_without_sorting,
};

mod dep_state;
mod engine_name;
mod env_hash;
mod global_virtual_store_path;
mod object_hasher;

/// Hex/base64 encoding option for [`hash_object_with_encoding`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashEncoding {
    Base64,
    Hex,
}

#[cfg(test)]
mod tests;
