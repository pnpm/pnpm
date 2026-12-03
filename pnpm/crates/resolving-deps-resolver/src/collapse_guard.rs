//! What stops a peer-dependent variant from collapsing into a larger one.

use pnpm_deps_path::DepPath;
use rustc_hash::{
    FxHashMap as HashMap,
    FxHashSet as HashSet,
};

/// Whether a collapse may add an optional peer the smaller variant lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OptionalPeerScope {
    /// The larger variant may resolve optional peers the smaller one lacks.
    Workspace,
    /// A variant never collapses into one that resolves an optional peer it
    /// lacks.
    Project,
}

/// `depPath → names` of the optional peers that variant leaves unbound
/// because an importer rejected every candidate for them.
pub(crate) type UnboundOptionalPeers = HashMap<DepPath, HashSet<String>>;

/// What stops a variant from collapsing into a larger one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CollapseGuard<'a> {
    pub(crate) optional_peers: OptionalPeerScope,
    /// A listed variant never collapses into one that resolves a listed
    /// peer, whatever [`Self::optional_peers`] allows.
    pub(crate) unbound_optional_peers: Option<&'a UnboundOptionalPeers>,
}

impl From<OptionalPeerScope> for CollapseGuard<'_> {
    fn from(optional_peers: OptionalPeerScope) -> Self {
        CollapseGuard { optional_peers, unbound_optional_peers: None }
    }
}
