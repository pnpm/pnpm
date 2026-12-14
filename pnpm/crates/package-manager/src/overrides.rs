//! Apply parsed `pnpm.overrides` to a `PackageManifest` before
//! downstream consumers read its dependency maps.
//!
//! The rewrite is a manifest hook that fires on every manifest
//! read during resolution. Pacquet uses the same rewrite both for
//! frozen-lockfile freshness checks and for the fresh resolver's
//! manifest hook.
//!
//! The hook never touches the on-disk `package.json`, mutation
//! happens through [`pnpm_package_manifest::PackageManifest::value_mut`]
//! on the in-memory `Value` only.

pub use dependency_matcher::OverriddenDependencyMatcher;
pub use dependency_rewriter::{
    overrides_catalog_reference_rewriter,
    overrides_dependency_rewriter,
};
pub(crate) use selectors::{
    matches_target,
    parse_declared_range,
};

mod converge;
mod dependency_matcher;
mod dependency_rewriter;
mod meta_only_peers;
mod selectors;

use converge::{
    ConvergeOverride,
    GroupWalk,
    ManifestOwner,
};
use node_semver::Version;
use pnpm_catalogs_types::Catalogs;
use pnpm_config_parse_overrides::{
    PackageSelector,
    VersionOverride,
};
use pnpm_local_spec::LocalSpec;
use pnpm_matcher::WildcardMatcher;
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_resolving_npm_resolver::is_valid_dist_tag;
use pnpm_resolving_resolver_base::is_valid_peer_range;
use pnpm_workspace_spec::WorkspaceSpec;
use serde_json::Value;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
        HashSet,
    },
    path::Path,
    sync::{
        Arc,
        Mutex,
    },
};

/// In-memory hook that applies the parsed `pnpm.overrides` set to a
/// manifest. Cheap to construct, partitioning the overrides into the
/// parent-scoped vs. generic vs. convergence buckets happens once, and
/// each call to [`Self::apply`] walks the dep maps in place.
pub struct VersionsOverrider {
    /// Overrides whose key carries a `parent>child` shape, only
    /// applied when the manifest being rewritten matches the parent
    /// half (name + optional range).
    parent_scoped: Vec<ResolvedOverride>,
    /// Generic overrides (no parent half). Apply to every manifest.
    generic: Vec<ResolvedOverride>,
    /// Convergence overrides (`"pkg@"`), keyed by target package name
    /// (at most one per name, the overrides map's keys are unique).
    /// Consulted only for edges no explicit override claims.
    converge: HashMap<String, ConvergeOverride>,
    /// Every declared semver range seen for packages that have a
    /// convergence override, whether or not the override's version
    /// satisfied it. Feeds the staleness check for convergence
    /// overrides after a full resolution. Edges claimed by an explicit
    /// override are not recorded, the convergence override never
    /// governs them.
    converge_declared_ranges: Mutex<HashMap<String, HashSet<String>>>,
    /// Raw selectors of the explicit overrides that rewrote at least one
    /// edge. Read by the unused-override warning after a full resolution.
    applied_selectors: Mutex<HashSet<String>>,
    /// Raw selector of an applied override, mapped to the selectors of the
    /// overrides that matched the same edges just as specifically but lost
    /// to it by declaration order.
    override_conflicts: Mutex<BTreeMap<String, BTreeSet<String>>>,
    /// Workspace catalogs used to dereference `catalog:` dependency
    /// specifiers when matching overrides.
    catalogs: Catalogs,
}

/// `VersionOverride` augmented with pre-compiled glob matchers, pre-parsed
/// selector range bounds, and a pre-parsed [`LocalSpec`] for the values naming
/// a local path. Splitting once at construction time avoids re-parsing them on
/// every manifest read.
struct ResolvedOverride {
    inner: VersionOverride,
    parent_name_matcher: Option<WildcardMatcher>,
    target_name_matcher: WildcardMatcher,
    parent_bound: selectors::SelectorBound,
    target_bound: selectors::SelectorBound,
    local_target: Option<LocalSpec>,
}

/// The override an edge gets, and the equally specific overrides that lost
/// to it by declaration order.
pub(super) struct OverrideChoice<'a> {
    chosen: &'a ResolvedOverride,
    /// The candidates of the specificity tier `chosen` came from. Empty
    /// when `chosen` was the only one.
    top_tier: Vec<&'a ResolvedOverride>,
}

impl<'a> OverrideChoice<'a> {
    fn untied(chosen: &'a ResolvedOverride) -> Self {
        Self { chosen, top_tier: Vec::new() }
    }
}

pub(super) struct EdgeOverride<'a> {
    choice: OverrideChoice<'a>,
    /// The package an alias points to, when the override names that
    /// package and not the dependency as declared.
    aliased_package: Option<String>,
}

impl<'a> EdgeOverride<'a> {
    fn new(choice: OverrideChoice<'a>, view: &selectors::EdgeView<'_>) -> Self {
        Self { choice, aliased_package: view.aliased_package().map(str::to_string) }
    }

    fn rule(&self) -> &'a ResolvedOverride {
        self.choice.chosen
    }

    /// The specifier the override writes for the edge into a manifest in
    /// `manifest_dir`.
    fn render(&self, manifest_dir: Option<&Path>) -> String {
        self.rule().render_for(self.aliased_package.as_deref(), manifest_dir)
    }

    /// Whether the override's value can stand as the range of a peer. A
    /// value that keeps an alias must be a version range: the peer resolver
    /// reads the range of an `npm:` alias, and it reads a `workspace:`
    /// alias as any version.
    fn writes_peer_range(&self, manifest_dir: Option<&Path>) -> bool {
        if self.aliased_package.is_some() && self.rule().keeps_alias() {
            return parse_declared_range(&self.rule().inner.new_bare_specifier).is_some();
        }
        is_valid_peer_range(&self.rule().render(manifest_dir))
    }
}

impl ResolvedOverride {
    fn new(override_entry: &VersionOverride, root_dir: &Path) -> Self {
        let parent_spec = override_entry.parent_pkg
            .as_ref()
            .and_then(|parent| parent.bare_specifier.as_deref());
        let target_spec = override_entry.target_pkg.bare_specifier.as_deref();
        Self {
            parent_name_matcher: override_entry.parent_pkg
                .as_ref()
                .map(|parent| WildcardMatcher::new(&parent.name)),
            target_name_matcher: WildcardMatcher::new(&override_entry.target_pkg.name),
            parent_bound: selectors::SelectorBound::parse(parent_spec),
            target_bound: selectors::SelectorBound::parse(target_spec),
            inner: override_entry.clone(),
            local_target: LocalSpec::parse_filesystem(&override_entry.new_bare_specifier, root_dir)
                .or_else(|| {
                    LocalSpec::parse_workspace_path(&override_entry.new_bare_specifier, root_dir)
                }),
        }
    }

    /// The specifier this override writes for a dependency it matched
    /// through `aliased_package`, the package an alias points to. A
    /// value that selects a version of the overridden package keeps naming
    /// that package, so the dependency stays an alias of it.
    fn render_for(&self, aliased_package: Option<&str>, manifest_dir: Option<&Path>) -> String {
        aliased_package
            .and_then(|package| self.render_keeping_alias(package))
            .unwrap_or_else(|| self.render(manifest_dir))
    }

    /// The specifier that keeps a dependency an alias of `package` at the
    /// version this override selects. `None` when the value names another
    /// source, which replaces the alias.
    fn render_keeping_alias(&self, package: &str) -> Option<String> {
        let value = &self.inner.new_bare_specifier;
        self.keeps_alias()
            .then(|| match WorkspaceSpec::parse(value) {
                Some(workspace) => WorkspaceSpec::new(workspace.version, Some(package)).to_string(),
                None => format!("npm:{package}@{value}"),
            })
    }

    /// Whether the value selects a version of the overridden package: a
    /// version, a range, a dist-tag, or a `workspace:` range.
    fn keeps_alias(&self) -> bool {
        let value = &self.inner.new_bare_specifier;
        self.local_target.is_none()
            && match WorkspaceSpec::parse(value) {
                Some(workspace) => workspace.alias.is_none(),
                None => parse_declared_range(value).is_some() || is_valid_dist_tag(value),
            }
    }

    /// The specifier this override writes into a manifest in
    /// `manifest_dir`.
    fn render(&self, manifest_dir: Option<&Path>) -> String {
        match &self.local_target {
            Some(target) => target.render(manifest_dir),
            _ => self.inner.new_bare_specifier.clone(),
        }
    }
}

impl VersionsOverrider {
    /// Build the hook from the parsed overrides set produced by
    /// [`pnpm_config_parse_overrides::parse_overrides`].
    #[must_use]
    pub fn new(overrides: &[VersionOverride], root_dir: &Path) -> Self {
        let mut parent_scoped = Vec::new();
        let mut generic = Vec::new();
        let mut converge = HashMap::new();
        for override_entry in overrides {
            if override_entry.converge {
                converge.insert(
                    override_entry.target_pkg.name.clone(),
                    ConvergeOverride {
                        new_bare_specifier: override_entry.new_bare_specifier.clone(),
                        version: Version::parse(&override_entry.new_bare_specifier).ok(),
                    },
                );
            } else if override_entry.parent_pkg.is_some() {
                parent_scoped.push(ResolvedOverride::new(override_entry, root_dir));
            } else {
                generic.push(ResolvedOverride::new(override_entry, root_dir));
            }
        }
        VersionsOverrider {
            parent_scoped,
            generic,
            converge,
            converge_declared_ranges: Mutex::new(HashMap::new()),
            applied_selectors: Mutex::new(HashSet::new()),
            override_conflicts: Mutex::new(BTreeMap::new()),
            catalogs: Catalogs::new(),
        }
    }

    /// Dereference `catalog:` dependency specifiers against `catalogs`
    /// when matching overrides.
    #[must_use]
    pub fn with_catalogs(mut self, catalogs: &Catalogs) -> Self {
        if !self.parent_scoped.is_empty() || !self.generic.is_empty() {
            self.catalogs.clone_from(catalogs);
        }
        self
    }

    /// `true` when the hook has no entries and can be skipped.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.parent_scoped.is_empty()
            && self.generic.is_empty()
            && self.converge.is_empty()
    }

    /// Snapshot of the raw selectors of every explicit override that
    /// rewrote at least one edge so far. Complete only after a full
    /// resolution has streamed every manifest through this hook.
    /// Convergence overrides are never recorded.
    #[must_use]
    pub fn applied_selectors(&self) -> HashSet<String> {
        self.applied_selectors
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Snapshot of the conflicts seen so far: the raw selector of each
    /// applied override, mapped to the selectors of the equally specific
    /// overrides it won against by declaration order. Complete only after a
    /// full resolution, like [`Self::applied_selectors`].
    #[must_use]
    pub fn override_conflicts(&self) -> BTreeMap<String, BTreeSet<String>> {
        self.override_conflicts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Apply the override set to `manifest` in place. `manifest_dir`
    /// is the directory containing the manifest (used as the base for
    /// re-relativizing `link:` / `file:` overrides that were
    /// specified relative to the `root_dir` passed to
    /// [`Self::new`]). For the root project manifest,
    /// `manifest_dir == Some(root_dir)`.
    pub fn apply(&self, manifest: &mut PackageManifest, manifest_dir: Option<&Path>) {
        self.apply_to_value(manifest.value_mut(), manifest_dir);
    }

    /// Apply the override set to an importer's manifest JSON value in place.
    pub fn apply_to_value(&self, manifest: &mut Value, manifest_dir: Option<&Path>) {
        self.walk(manifest, manifest_dir, ManifestOwner::Importer);
    }

    fn walk(&self, manifest: &mut Value, manifest_dir: Option<&Path>, owner: ManifestOwner) {
        let applicable_parent_scoped = self.applicable_parent_scoped(manifest);

        for group in
            [DependencyGroup::Prod, DependencyGroup::Optional, DependencyGroup::Dev].iter().copied()
        {
            let walk = GroupWalk { group, owner };
            self.override_group(manifest, walk, &applicable_parent_scoped, manifest_dir);
        }
        self.override_peer_group(manifest, &applicable_parent_scoped, manifest_dir);
        self.remove_meta_only_peers(manifest, &applicable_parent_scoped);
    }

    /// Apply overrides to the shared manifest value of a dependency the
    /// resolver reads, cloning only when at least one configured override
    /// can rewrite the manifest.
    #[must_use]
    pub fn apply_to_arc(&self, manifest: Arc<Value>, manifest_dir: Option<&Path>) -> Arc<Value> {
        if self.is_empty() {
            return manifest;
        }
        if !self.has_applicable_override(&manifest) {
            // Nothing rewrites, so the shared value is returned as-is,
            // but the declared ranges of converge-governed edges must
            // still reach the staleness collector (the walk records them
            // as a side effect, and it is skipped here).
            self.record_converge_declared_ranges(&manifest);
            return manifest;
        }
        let mut cloned = (*manifest).clone();
        self.walk(&mut cloned, manifest_dir, ManifestOwner::Dependency);
        Arc::new(cloned)
    }

    pub(crate) fn has_applicable_override(&self, value: &Value) -> bool {
        let applicable_parent_scoped = self.applicable_parent_scoped(value);
        [
            DependencyGroup::Prod,
            DependencyGroup::Optional,
            DependencyGroup::Dev,
            DependencyGroup::Peer,
        ]
        .iter()
        .copied()
        .any(|group| self.group_has_override(value, group, &applicable_parent_scoped))
            || self.has_meta_only_peer_removal(value, &applicable_parent_scoped)
    }

    fn group_has_override(
        &self,
        value: &Value,
        group: DependencyGroup,
        applicable_parent_scoped: &[&ResolvedOverride],
    ) -> bool {
        let key: &'static str = group.into();
        let Some(map) = value.get(key).and_then(Value::as_object) else {
            return false;
        };

        map.iter()
            .any(|(name, spec)| {
                spec.as_str()
                    .is_some_and(|spec| {
                        self.choose_override(Some(group), applicable_parent_scoped, name, spec)
                            .is_some()
                            || self.converge_applies(name, spec)
                    })
            })
    }

    fn override_group(
        &self,
        value: &mut Value,
        walk: GroupWalk,
        applicable_parent_scoped: &[&ResolvedOverride],
        manifest_dir: Option<&Path>,
    ) {
        let key: &'static str = walk.group.into();
        let Some(map) = value.get_mut(key).and_then(Value::as_object_mut) else {
            return;
        };

        let entries: Vec<(String, String)> = map
            .iter()
            .filter_map(|(name, spec)| {
                spec.as_str()
                    .map(|spec_str| (name.clone(), spec_str.to_string()))
            })
            .collect();

        let mut removed_optionals = Vec::new();
        for (name, spec) in entries {
            if self.override_group_entry(
                map,
                walk,
                applicable_parent_scoped,
                manifest_dir,
                &name,
                &spec,
            ) && walk.group == DependencyGroup::Optional
            {
                removed_optionals.push(name);
            }
        }

        remove_duplicate_regular_dependencies(value, &removed_optionals);
    }

    /// Rewrites or removes a single entry in `map` and returns `true` when
    /// the entry was removed (`"-"`).
    fn override_group_entry(
        &self,
        map: &mut serde_json::Map<String, Value>,
        walk: GroupWalk,
        applicable_parent_scoped: &[&ResolvedOverride],
        manifest_dir: Option<&Path>,
        name: &str,
        spec: &str,
    ) -> bool {
        let Some(chosen) =
            self.choose_edge_override(Some(walk.group), applicable_parent_scoped, name, spec)
        else {
            let new_spec = if walk.records_converge_ranges() {
                self.converge_dep(name, spec)
            } else {
                self.converged_spec(name, spec)
            };
            if let Some(new_spec) = new_spec {
                map.insert(name.to_string(), Value::String(new_spec));
            }
            return false;
        };
        self.record_applied(&chosen.choice);

        if chosen.rule().inner.new_bare_specifier == "-" {
            map.remove(name);
            return true;
        }

        map.insert(name.to_string(), Value::String(chosen.render(manifest_dir)));
        false
    }

    fn override_peer_group(
        &self,
        value: &mut Value,
        applicable_parent_scoped: &[&ResolvedOverride],
        manifest_dir: Option<&Path>,
    ) {
        let entries: Vec<(String, String)> = value
            .get("peerDependencies")
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .filter_map(|(name, spec)| {
                        spec.as_str()
                            .map(|spec_str| (name.clone(), spec_str.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();

        for (name, spec) in entries {
            self.override_peer_entry(value, applicable_parent_scoped, manifest_dir, name, &spec);
        }
    }

    fn override_peer_entry(
        &self,
        value: &mut Value,
        applicable_parent_scoped: &[&ResolvedOverride],
        manifest_dir: Option<&Path>,
        name: String,
        spec: &str,
    ) {
        let Some(chosen) = self.choose_edge_override(
            Some(DependencyGroup::Peer),
            applicable_parent_scoped,
            &name,
            spec,
        ) else {
            if let Some(new_spec) = self.converge_dep(&name, spec) {
                insert_peer_dependency(value, name, new_spec);
            }
            return;
        };
        if chosen.rule().inner.new_bare_specifier == "-" {
            self.record_applied(&chosen.choice);
            remove_peer_dependency(value, &name);
            return;
        }
        if chosen.writes_peer_range(manifest_dir) {
            self.record_applied(&chosen.choice);
            insert_peer_dependency(value, name, chosen.render(manifest_dir));
        } else if chosen.aliased_package.is_none() {
            self.record_matched(&chosen.choice);
        }
    }

    /// Resolve the specifier the override set imposes on a dependency
    /// edge that has no declaring manifest, a peer pnpm auto-installs.
    /// `"-"` means the edge is dropped. Parent-scoped overrides never
    /// apply: there is no parent manifest to match them against.
    /// `pkg_dir` is the directory of the package the edge is added to, so
    /// a `link:` / `file:` target stays relative to it instead of
    /// hard-coding this machine's layout into the lockfile.
    ///
    /// Such an edge never reaches [`Self::apply`], so the convergence
    /// collector must not see it either, a range no manifest declares
    /// would skew the staleness verdict.
    #[must_use]
    pub fn override_for_undeclared_dependency(
        &self,
        dep_name: &str,
        dep_spec: &str,
        pkg_dir: &Path,
    ) -> Option<String> {
        if let Some(chosen) = self.choose_edge_override(None, &[], dep_name, dep_spec) {
            self.record_applied(&chosen.choice);
            if chosen.rule().inner.new_bare_specifier == "-" {
                return Some("-".to_string());
            }
            return Some(chosen.render(Some(pkg_dir)));
        }
        self.converged_spec(dep_name, dep_spec)
    }

    /// An [`OverriddenDependencyMatcher`] bound to `manifest`, so the
    /// parent-scoped overrides that manifest answers to are selected once
    /// rather than once per dependency asked about.
    #[must_use]
    pub fn dependency_matcher<'a>(&'a self, manifest: &Value) -> OverriddenDependencyMatcher<'a> {
        OverriddenDependencyMatcher {
            overrider: self,
            applicable_parent_scoped: self.applicable_parent_scoped(manifest),
        }
    }

    /// Records the chosen override and every tie as matched, without a
    /// conflict, for a choice that left the edge as declared.
    fn record_matched(&self, choice: &OverrideChoice<'_>) {
        let mut applied =
            self.applied_selectors.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for entry in std::iter::once(choice.chosen).chain(choice.tied()) {
            record_selector(&mut applied, entry);
        }
    }

    /// Records the chosen override as applied. A tied override with the same
    /// value counts as applied too, and one with a different value is
    /// recorded as a conflict.
    fn record_applied<'b>(&self, choice: &OverrideChoice<'b>) -> &'b ResolvedOverride {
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

fn remove_duplicate_regular_dependencies(value: &mut Value, removed_optionals: &[String]) {
    if !removed_optionals.is_empty()
        && let Some(prod_deps) = value.get_mut("dependencies").and_then(Value::as_object_mut)
    {
        for name in removed_optionals {
            prod_deps.remove(name);
        }
    }
}

/// Rewrite a peer's range, as long as the manifest still declares a
/// `peerDependencies` object.
fn insert_peer_dependency(value: &mut Value, name: String, spec: String) {
    if let Some(peers) = value.get_mut("peerDependencies").and_then(Value::as_object_mut) {
        peers.insert(name, Value::String(spec));
    }
}

fn remove_peer_dependency(value: &mut Value, name: &str) {
    for field in ["peerDependencies", "peerDependenciesMeta"] {
        if let Some(peers) = value.get_mut(field).and_then(Value::as_object_mut) {
            peers.remove(name);
        }
    }
}

#[cfg(test)]
mod tests;
