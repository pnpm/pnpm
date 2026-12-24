use crate::{
    PkgName,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
};
use pnpm_package_manifest::DependencyGroup;
use serde::{
    Deserialize,
    Serialize,
};
use std::collections::{
    HashMap,
    HashSet,
};

/// Whether an install may skip a direct dependency that the host cannot
/// install. Unlike [`crate::SnapshotEntry::optional`], an `Optional` edge
/// does not make `--no-optional` leave the dependency out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectEdge {
    Required,
    /// An `optionalDependencies` entry, or one
    /// [`ProjectSnapshot::dependencies_meta`] marks `optional`.
    Optional,
}

/// Snapshot of a single project.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSnapshot {
    /// Direct-dependency specifiers, keyed by alias. The v9 lockfile file
    /// format does not carry a top-level `specifiers` map (each specifier is
    /// inlined next to its resolved version in the dependency blocks (see
    /// [`ResolvedDependencySpec`])) so this field is never serialized. pnpm's
    /// in-memory [`ProjectSnapshot`] keeps it for catalog-snapshot construction,
    /// and pacquet does the same; it also still deserializes from older
    /// lockfiles that recorded it.
    #[serde(default, skip_serializing)]
    pub specifiers: Option<HashMap<String, String>>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub dependencies: Option<ResolvedDependencyMap>,
    // Field order mirrors the v9 importer block pnpm writes: `dependencies`,
    // then `devDependencies`, then `optionalDependencies`.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub dev_dependencies: Option<ResolvedDependencyMap>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub optional_dependencies: Option<ResolvedDependencyMap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependencies_meta: Option<serde_json::Value>, // TODO: DependenciesMeta
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publish_directory: Option<String>,
    /// `Some(false)` when workspace links must ignore [`Self::publish_directory`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_directory: Option<bool>,
}

impl ProjectSnapshot {
    /// The [`Self::publish_directory`] that `link:` references to this
    /// importer point at. `None` when [`Self::link_directory`] is `false`.
    #[must_use]
    pub fn linked_publish_directory(&self) -> Option<&str> {
        self.publish_directory
            .as_deref()
            .filter(|_| self.link_directory.unwrap_or(true))
    }

    /// The [`Self::publish_directory`] and [`Self::link_directory`] an
    /// importer records for a project with `manifest`.
    #[must_use]
    pub fn recorded_publish_config(manifest: &serde_json::Value) -> (Option<&str>, Option<bool>) {
        let publish_directory = pnpm_package_manifest::publish_directory(manifest);
        let ignores_publish_directory = publish_directory.is_some()
            && pnpm_package_manifest::linked_publish_directory(manifest).is_none();
        (publish_directory, ignores_publish_directory.then_some(false))
    }

    /// Lookup dependency map according to group.
    #[must_use]
    pub fn get_map_by_group(&self, group: DependencyGroup) -> Option<&'_ ResolvedDependencyMap> {
        match group {
            DependencyGroup::Prod => self.dependencies.as_ref(),
            DependencyGroup::Optional => self.optional_dependencies.as_ref(),
            DependencyGroup::Dev => self.dev_dependencies.as_ref(),
            DependencyGroup::Peer => None,
        }
    }

    /// Keep the direct dependencies, and their `specifiers`, for which
    /// `keep` holds.
    pub fn retain_dependencies(&mut self, mut keep: impl FnMut(DependencyGroup, &PkgName) -> bool) {
        for (group, map) in [
            (DependencyGroup::Prod, &mut self.dependencies),
            (DependencyGroup::Dev, &mut self.dev_dependencies),
            (DependencyGroup::Optional, &mut self.optional_dependencies),
        ] {
            if let Some(map) = map {
                map.retain(|name, _| keep(group, name));
            }
        }
        let Some(specifiers) = &mut self.specifiers else { return };
        let kept: std::collections::HashSet<String> =
            [&self.dependencies, &self.dev_dependencies, &self.optional_dependencies]
                .into_iter()
                .flatten()
                .flat_map(HashMap::keys)
                .map(PkgName::to_string)
                .collect();
        specifiers.retain(|alias, _| kept.contains(alias));
    }

    /// Iterate over combination of dependency maps according to groups.
    pub fn dependencies_by_groups(
        &self,
        groups: impl IntoIterator<Item = DependencyGroup>,
    ) -> impl Iterator<Item = (&'_ PkgName, &'_ ResolvedDependencySpec)> {
        groups
            .into_iter()
            .filter_map(|group| self.get_map_by_group(group))
            .flatten()
    }

    /// The direct dependency declared as `alias`, in any group.
    #[must_use]
    pub fn direct_dependency(&self, alias: &PkgName) -> Option<&'_ ResolvedDependencySpec> {
        [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional]
            .into_iter()
            .filter_map(|group| self.get_map_by_group(group))
            .find_map(|dependencies| dependencies.get(alias))
    }

    /// Every direct dependency, with its [`DirectEdge`].
    pub fn direct_edges(
        &self,
    ) -> impl Iterator<Item = (&'_ PkgName, &'_ ResolvedDependencySpec, DirectEdge)> {
        let meta_optional: HashSet<&str> =
            pnpm_package_manifest::meta_optional_dependencies(self.dependencies_meta.as_ref())
                .collect();
        let declared = self
            .dependencies_by_groups([DependencyGroup::Prod, DependencyGroup::Dev])
            .map(move |(alias, spec)| {
                let edge = if !meta_optional.is_empty()
                    && meta_optional.contains(alias.to_string().as_str())
                {
                    DirectEdge::Optional
                } else {
                    DirectEdge::Required
                };
                (alias, spec, edge)
            });
        let optional = self
            .dependencies_by_groups([DependencyGroup::Optional])
            .map(|(alias, spec)| (alias, spec, DirectEdge::Optional));
        declared.chain(optional)
    }

    /// `meta`, a `dependenciesMeta` value, as the next lockfile format records
    /// it: the `injected`, `optional`, and `tool` flags `meta` sets on the dependencies
    /// of this importer, such as `{"<alias>": {"injected": true}}`. `None`
    /// when there is none.
    #[must_use]
    pub fn recorded_dependencies_meta(
        &self,
        meta: Option<&serde_json::Value>,
    ) -> Option<serde_json::Value> {
        let groups = [DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional];
        let recorded: serde_json::Map<String, serde_json::Value> = self
            .dependencies_by_groups(groups)
            .map(|(alias, _)| alias.to_string())
            .filter_map(|alias| {
                let entry = meta.and_then(|meta| meta.get(&alias));
                let flag = |name: &str| {
                    entry
                        .and_then(|entry| entry.get(name))
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false)
                };
                crate::next_format::RecordedMetaFlags {
                    injected: flag("injected"),
                    optional: flag("optional"),
                    tool: flag("tool"),
                }
                .entry()
                .map(|entry| (alias, entry))
            })
            .collect();
        (!recorded.is_empty()).then_some(serde_json::Value::Object(recorded))
    }
}

mod tools;

#[cfg(test)]
mod tests;
