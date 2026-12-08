//! A fast path for the lockfile's regular block YAML.
//!
//! `serde_saphyr` scans at roughly 10 MB/s, which makes parsing a
//! multi-hundred-kilobyte `pnpm-lock.yaml` the dominant cost of an install
//! that needs the lockfile. The lockfile emitter only ever writes a small,
//! regular subset of block YAML, so this module parses that subset with a
//! line-oriented, zero-copy scanner into a borrowed tree and drives serde's
//! `Deserialize` from the tree.
//!
//! Anything outside the subset (anchors, aliases, tags, explicit `?` keys,
//! multi-line plain or flow scalars, oversized keys, document markers)
//! makes the parse bail, and the caller falls back to `serde_saphyr` for
//! that chunk. Malformed input therefore still gets `serde_saphyr`'s error
//! at its place in the document, and a chunk outside the subset still
//! parses, just slower.

mod block_scalar;
mod de;
mod scalars;
mod scan;

use serde::de::DeserializeOwned;

/// Parse `text` as one block-style YAML document of the supported subset.
/// `None` when the document uses anything outside it.
pub(crate) fn parse_node(text: &str) -> Option<scan::Node<'_>> {
    scan::Parser::new(text).parse_root().ok()
}

/// `text` parsed with the fast path, `None` when it is outside the subset or
/// fails to deserialize; the caller then parses with `serde_saphyr`.
pub(crate) fn from_str<Parsed: DeserializeOwned>(text: &str) -> Option<Parsed> {
    let node = parse_node(text)?;
    <Parsed as serde::Deserialize>::deserialize(&node).ok()
}

#[cfg(test)]
mod tests;
