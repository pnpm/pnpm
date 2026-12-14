//! The override chosen for a dependency edge, and the bookkeeping of which
//! overrides applied and which competed.

use super::{
    ResolvedOverride,
    VersionsOverrider,
    parse_declared_range,
};
use pnpm_resolving_resolver_base::is_valid_peer_range;
use std::{
    collections::{
        BTreeSet,
        HashSet,
    },
    path::Path,
};

/// The override an edge gets, and the equally specific overrides that lost
/// to it by declaration order.
pub(super) struct OverrideChoice<'a> {
    pub(super) chosen: &'a ResolvedOverride,
    /// The candidates of the specificity tier `chosen` came from. Empty
    /// when `chosen` was the only one.
    pub(super) top_tier: Vec<&'a ResolvedOverride>,
}

impl<'a> OverrideChoice<'a> {
    pub(super) fn untied(chosen: &'a ResolvedOverride) -> Self {
        Self { chosen, top_tier: Vec::new() }
    }
}

pub(super) struct EdgeOverride<'a> {
    pub(super) choice: OverrideChoice<'a>,
    /// The package an alias points to, when the override names that
    /// package and not the dependency as declared.
    pub(super) aliased_package: Option<String>,
}

impl<'a> EdgeOverride<'a> {
    pub(super) fn new(choice: OverrideChoice<'a>, view: &super::selectors::EdgeView<'_>) -> Self {
        Self { choice, aliased_package: view.aliased_package().map(str::to_string) }
    }

    pub(super) fn rule(&self) -> &'a ResolvedOverride {
        self.choice.chosen
    }

    /// The specifier the override writes for the edge into a manifest in
    /// `manifest_dir`.
    pub(super) fn render(&self, manifest_dir: Option<&Path>) -> String {
        self.rule().render_for(self.aliased_package.as_deref(), manifest_dir)
    }

    /// Whether the override's value can stand as the range of a peer. A
    /// value that keeps an alias must be a version range: the peer resolver
    /// reads the range of an `npm:` alias, and it reads a `workspace:`
    /// alias as any version.
    pub(super) fn writes_peer_range(&self, manifest_dir: Option<&Path>) -> bool {
        if self.aliased_package.is_some() && self.rule().keeps_alias() {
            return parse_declared_range(&self.rule().inner.new_bare_specifier).is_some();
        }
        is_valid_peer_range(&self.rule().render(manifest_dir))
    }
}

impl VersionsOverrider {
    /// Records the chosen override and every tie as matched, without a
    /// conflict, for a choice that left the edge as declared.
    pub(super) fn record_matched(&self, choice: &OverrideChoice<'_>) {
        let mut applied =
            self.applied_selectors.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for entry in std::iter::once(choice.chosen).chain(choice.tied()) {
            record_selector(&mut applied, entry);
        }
    }

    /// Records the chosen override as applied. A tied override with the same
    /// value counts as applied too, and one with a different value is
    /// recorded as a conflict.
    pub(super) fn record_applied<'b>(&self, choice: &OverrideChoice<'b>) -> &'b ResolvedOverride {
        let chosen = choice.chosen;
        let mut applied =
            self.applied_selectors.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        record_selector(&mut applied, chosen);
        let mut conflicting = Vec::new();
        for other in choice.tied() {
            if other.inner.new_bare_specifier == chosen.inner.new_bare_specifier {
                record_selector(&mut applied, other);
            } else {
                conflicting.push(other);
            }
        }
        drop(applied);
        if conflicting.is_empty() {
            return chosen;
        }
        let mut conflicts =
            self.override_conflicts.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if !conflicts.contains_key(&chosen.inner.selector) {
            conflicts.insert(chosen.inner.selector.clone(), BTreeSet::new());
        }
        let tied = conflicts.get_mut(&chosen.inner.selector).expect("inserted above");
        for other in conflicting {
            if !tied.contains(&other.inner.selector) {
                tied.insert(other.inner.selector.clone());
            }
        }
        chosen
    }
}

fn record_selector(selectors: &mut HashSet<String>, entry: &ResolvedOverride) {
    if !selectors.contains(&entry.inner.selector) {
        selectors.insert(entry.inner.selector.clone());
    }
}
