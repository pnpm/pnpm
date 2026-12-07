//! Convergence overrides (`"pkg@": "<version>"`): the rewrite of the edges
//! their version satisfies, and the declared-range collector the staleness
//! check reads.

use super::{
    VersionsOverrider,
    parse_declared_range,
};
use node_semver::{
    Range,
    Version,
};
use pnpm_package_manifest::DependencyGroup;
use serde_json::Value;
use std::collections::{
    HashMap,
    HashSet,
};

/// Whose manifest an override walk reads. pnpm installs the
/// `devDependencies` of an importer only, so the `devDependencies` of a
/// dependency are never governed edges and stay out of the convergence
/// collector.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ManifestOwner {
    Importer,
    Dependency,
}

/// One dependency group of an override walk.
#[derive(Clone, Copy)]
pub(super) struct GroupWalk {
    pub(super) group: DependencyGroup,
    pub(super) owner: ManifestOwner,
}

impl GroupWalk {
    pub(super) fn records_converge_ranges(self) -> bool {
        self.group != DependencyGroup::Dev || self.owner == ManifestOwner::Importer
    }
}

/// A convergence override's replacement value, with the exact version
/// pre-parsed once at construction time. `version` is `None` when the
/// value isn't a parseable semver version (only reachable for
/// hand-built [`pnpm_config_parse_overrides::VersionOverride`] entries, [`pnpm_config_parse_overrides::parse_overrides`]
/// rejects such values); the override then never rewrites an edge,
/// matching how an unsatisfiable version behaves.
pub(super) struct ConvergeOverride {
    pub(super) new_bare_specifier: String,
    pub(super) version: Option<Version>,
}

impl VersionsOverrider {
    /// Snapshot of every declared range recorded so far for packages
    /// governed by a convergence override. Read by the staleness check
    /// after a full resolution has streamed every manifest through
    /// this hook.
    #[must_use]
    pub fn converge_declared_ranges(&self) -> HashMap<String, HashSet<String>> {
        self.converge_declared_ranges
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Record the declared ranges of every converge-governed edge in the
    /// dependency manifest `value`, without rewriting anything. Same
    /// edges as the rewrite walk of a dependency: an edge an explicit
    /// override claims, or a `devDependencies` edge ([`ManifestOwner`]),
    /// does not participate in the staleness verdict.
    pub(super) fn record_converge_declared_ranges(&self, value: &Value) {
        if self.converge.is_empty() {
            return;
        }
        let applicable_parent_scoped = self.applicable_parent_scoped(value);
        for group in [DependencyGroup::Prod, DependencyGroup::Optional, DependencyGroup::Peer] {
            let key: &'static str = group.into();
            let Some(map) = value.get(key).and_then(Value::as_object) else {
                continue;
            };
            for (name, spec) in map {
                let Some(spec) = spec.as_str() else { continue };
                if self
                    .choose_override(Some(group), &applicable_parent_scoped, name, spec)
                    .is_none()
                {
                    self.try_record_converge_range(name, spec);
                }
            }
        }
    }

    /// Consult the convergence override for an edge no explicit
    /// override claimed: record the declared range for the staleness
    /// check, then return the exact version when it satisfies the
    /// declared range, incompatible edges keep their own resolution.
    pub(super) fn converge_dep(&self, dep_name: &str, dep_spec: &str) -> Option<String> {
        let range = self.try_record_converge_range(dep_name, dep_spec)?;
        let entry = &self.converge[dep_name];
        let version = entry.version.as_ref()?;
        range.satisfies(version).then(|| entry.new_bare_specifier.clone())
    }

    /// [`Self::converge_dep`] without the collector side effect.
    pub(super) fn converged_spec(&self, dep_name: &str, dep_spec: &str) -> Option<String> {
        self.converge_applies(dep_name, dep_spec)
            .then(|| self.converge[dep_name].new_bare_specifier.clone())
    }

    /// Rewrite-only variant of [`Self::converge_dep`] for
    /// [`Self::has_applicable_override`]'s clone gate: same verdict,
    /// no collector side effect.
    pub(super) fn converge_applies(&self, dep_name: &str, dep_spec: &str) -> bool {
        self.converge
            .get(dep_name)
            .is_some_and(|entry| {
                entry.version
                    .as_ref()
                    .is_some_and(|version| {
                        parse_declared_range(dep_spec).is_some_and(|range| range.satisfies(version))
                    })
            })
    }

    /// When `dep_name` is converge-governed and `dep_spec` is a plain
    /// semver range, record the range into the staleness collector and
    /// return it parsed. `None` skips the edge entirely.
    fn try_record_converge_range(&self, dep_name: &str, dep_spec: &str) -> Option<Range> {
        self.converge.get(dep_name)?;
        let range = parse_declared_range(dep_spec)?;
        self.converge_declared_ranges
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(dep_name.to_string())
            .or_default()
            .insert(dep_spec.to_string());
        Some(range)
    }
}
