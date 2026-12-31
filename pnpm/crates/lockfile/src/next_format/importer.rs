//! The next format's importers. A dependency is its specifier alone when the
//! version follows from it, and `{specifier, version}` otherwise. Where the
//! project's scope does not say which snapshot it links, the dependency
//! adds `with`, and still leaves out a version that follows from the
//! specifier. A dependency `dependenciesMeta` marks `injected`, `optional`,
//! or `tool` adds `injected: true`, `optional: true`, or `tool: true`.
//!
//! A `runtime:` specifier is written as `tool:`, like the keys, and a `tool:`
//! specifier reads as `runtime:`, the spelling pnpm gives a
//! `devEngines.runtime` entry.
//!
//! The version follows from an exact version, from an `npm:` alias of an
//! exact version, from a `link:` or `file:` path, from a `catalog:`
//! specifier through the `catalogs` section, and from a `workspace:`
//! specifier through the injected package's `name@file:<path>` entry in
//! `packages`, or through the `name` the linked project's importer records.

use super::{
    NamedBindings,
    NextFormatError,
    linked::LinkedImporters,
};
use crate::{
    CatalogSnapshots,
    ImporterDepVersion,
    PkgName,
    ProjectSnapshot,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
    implied_version::{
        InjectedPaths,
        implied_version,
        link_path,
    },
};
use pnpm_tool_protocol::{
    RUNTIME_PROTOCOL,
    TOOL_PROTOCOL,
};
use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    Serializer,
    de::{
        self,
        MapAccess,
        Visitor,
    },
};
use std::collections::HashMap;

/// One dependency of an importer.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum NextImporterDep {
    Specifier(#[serde(serialize_with = "write_specifier")] String),
    Named(Box<NextNamedDep>),
    Resolved(Box<NextResolvedDep>),
}

/// A dependency whose version follows from its specifier, with the bindings
/// that name the snapshot, or marked `injected`, `optional`, or `tool`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NextNamedDep {
    #[serde(serialize_with = "write_specifier")]
    pub specifier: String,
    #[serde(default, rename = "with", skip_serializing_if = "Option::is_none")]
    pub peers: Option<NamedBindings>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub injected: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tool: bool,
}

#[expect(clippy::ptr_arg, reason = "the signature serde's `serialize_with` calls")]
fn write_specifier<Ser: Serializer>(
    specifier: &String,
    serializer: Ser,
) -> Result<Ser::Ok, Ser::Error> {
    match specifier.strip_prefix(RUNTIME_PROTOCOL) {
        Some(selector) => serializer.collect_str(&format_args!("{TOOL_PROTOCOL}{selector}")),
        _ => serializer.serialize_str(specifier),
    }
}

/// `specifier` with `tool:` spelled `runtime:`, so that it equals the version
/// it implies whichever way the manifest spells it.
pub(super) fn runtime_spelled(specifier: String) -> String {
    match specifier.strip_prefix(TOOL_PROTOCOL) {
        Some(selector) => format!("{RUNTIME_PROTOCOL}{selector}"),
        None => specifier,
    }
}

/// The map form of a dependency as read. `version` is absent when it
/// follows from the specifier.
#[derive(Deserialize)]
struct DepWire {
    specifier: String,
    #[serde(default)]
    version: Option<ImporterDepVersion>,
    #[serde(default, rename = "with")]
    peers: Option<NamedBindings>,
    #[serde(default)]
    injected: bool,
    #[serde(default)]
    optional: bool,
    #[serde(default)]
    tool: bool,
}

impl From<DepWire> for NextImporterDep {
    fn from(wire: DepWire) -> Self {
        let DepWire {
            specifier,
            version,
            peers,
            injected,
            optional,
            tool,
        } = wire;
        let flags = RecordedMetaFlags { injected, optional, tool };
        let specifier = runtime_spelled(specifier);
        match (version, peers) {
            (Some(version), peers) => NextImporterDep::Resolved(Box::new(NextResolvedDep {
                specifier,
                version,
                peers,
                injected,
                optional,
                tool,
            })),
            (None, None) if flags.is_empty() => NextImporterDep::Specifier(specifier),
            (None, peers) => NextImporterDep::Named(Box::new(NextNamedDep {
                specifier,
                peers,
                injected,
                optional,
                tool,
            })),
        }
    }
}

/// A string is the specifier and a map one of the other forms, read directly
/// rather than through an untagged enum's buffering.
impl<'de> Deserialize<'de> for NextImporterDep {
    fn deserialize<Deser: Deserializer<'de>>(deserializer: Deser) -> Result<Self, Deser::Error> {
        struct DepVisitor;

        impl<'de> Visitor<'de> for DepVisitor {
            type Value = NextImporterDep;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a specifier, or a map of specifier with version or bindings")
            }

            fn visit_str<Error: de::Error>(self, text: &str) -> Result<NextImporterDep, Error> {
                Ok(NextImporterDep::Specifier(runtime_spelled(text.to_owned())))
            }

            fn visit_string<Error: de::Error>(
                self,
                text: String,
            ) -> Result<NextImporterDep, Error> {
                Ok(NextImporterDep::Specifier(runtime_spelled(text)))
            }

            fn visit_map<Map: MapAccess<'de>>(
                self,
                map: Map,
            ) -> Result<NextImporterDep, Map::Error> {
                DepWire::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(NextImporterDep::from)
            }
        }

        deserializer.deserialize_any(DepVisitor)
    }
}

fn write_version<Ser: Serializer>(
    version: &ImporterDepVersion,
    serializer: Ser,
) -> Result<Ser::Ok, Ser::Error> {
    super::write_reference(version, version.ver_peer(), serializer)
}

/// A dependency whose version is written out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NextResolvedDep {
    #[serde(serialize_with = "write_specifier")]
    pub specifier: String,
    #[serde(serialize_with = "write_version")]
    pub version: ImporterDepVersion,
    /// The bindings that name the snapshot, where the project's scope does
    /// not select it.
    #[serde(default, rename = "with", skip_serializing_if = "Option::is_none")]
    pub peers: Option<NamedBindings>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub injected: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tool: bool,
}

pub type NextImporterDeps = HashMap<PkgName, NextImporterDep>;

/// An importer of the next format. The fields mirror [`ProjectSnapshot`]'s.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextImporter {
    /// The project's package name, recorded when a `workspace:` dependency
    /// of another project links to it, so that dependency can be its
    /// specifier alone and the reader can find the link's target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub dependencies: Option<NextImporterDeps>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub dev_dependencies: Option<NextImporterDeps>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "crate::serialize_yaml::sorted_map_opt"
    )]
    pub optional_dependencies: Option<NextImporterDeps>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_directory: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_directory: Option<bool>,
}

impl NextImporter {
    fn groups(&self) -> impl Iterator<Item = &NextImporterDeps> {
        [&self.dependencies, &self.dev_dependencies, &self.optional_dependencies]
            .into_iter()
            .flatten()
    }

    fn groups_mut(&mut self) -> impl Iterator<Item = &mut NextImporterDeps> {
        [&mut self.dependencies, &mut self.dev_dependencies, &mut self.optional_dependencies]
            .into_iter()
            .flatten()
    }

    /// Every dependency whose version is written out, which after
    /// [`Self::resolve_specifiers`] is every dependency.
    pub fn resolved_dependencies(&self) -> impl Iterator<Item = (&PkgName, &NextResolvedDep)> {
        self.groups()
            .flat_map(HashMap::iter)
            .filter_map(|(alias, dep)| match dep {
                NextImporterDep::Resolved(dep) => Some((alias, dep.as_ref())),
                NextImporterDep::Specifier(_) | NextImporterDep::Named(_) => None,
            })
    }

    /// This importer with every version written out.
    pub fn resolve_specifiers(
        mut self,
        id: &str,
        implied: Implied<'_>,
    ) -> Result<Self, NextFormatError> {
        for map in self.groups_mut() {
            resolve_map(id, map, implied)?;
        }
        Ok(self)
    }

    /// This importer, `id`, with every dependency whose version follows
    /// from its specifier written without the version: the specifier alone,
    /// or with the bindings that name the snapshot.
    #[must_use]
    pub fn collapsed(&self, id: &str, implied: Implied<'_>) -> NextImporter {
        let mut collapsed = self.clone();
        for map in collapsed.groups_mut() {
            for (alias, dep) in map.iter_mut() {
                collapse(id, alias, dep, implied);
            }
        }
        collapsed
    }

    /// Today's importer, with `version` giving each dependency's version.
    pub fn project_snapshot(
        &self,
        version: impl Fn(&PkgName, &NextResolvedDep) -> ImporterDepVersion,
    ) -> ProjectSnapshot {
        let map = |deps: &Option<NextImporterDeps>| {
            deps.as_ref().map(|deps| resolved_map(deps, &version))
        };
        ProjectSnapshot {
            specifiers: None,
            dependencies: map(&self.dependencies),
            dev_dependencies: map(&self.dev_dependencies),
            optional_dependencies: map(&self.optional_dependencies),
            dependencies_meta: self.recorded_dependencies_meta(),
            publish_directory: self.publish_directory.clone(),
            link_directory: self.link_directory,
        }
    }

    /// The `dependenciesMeta` the `injected`, `optional`, and `tool`
    /// dependencies stand for.
    fn recorded_dependencies_meta(&self) -> Option<serde_json::Value> {
        let meta: serde_json::Map<String, serde_json::Value> = self
            .groups()
            .flat_map(HashMap::iter)
            .filter_map(|(alias, dep)| {
                dep.flags()
                    .entry()
                    .map(|entry| (alias.to_string(), entry))
            })
            .collect();
        (!meta.is_empty()).then_some(serde_json::Value::Object(meta))
    }
}

/// The `dependenciesMeta` flags the next format records on a dependency.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct RecordedMetaFlags {
    pub(crate) injected: bool,
    pub(crate) optional: bool,
    pub(crate) tool: bool,
}

impl RecordedMetaFlags {
    fn is_empty(self) -> bool {
        !self.injected && !self.optional && !self.tool
    }

    /// The `dependenciesMeta` entry these flags stand for, or `None` when
    /// none is set.
    pub(crate) fn entry(self) -> Option<serde_json::Value> {
        let mut entry = serde_json::Map::new();
        if self.injected {
            entry.insert("injected".to_string(), serde_json::Value::Bool(true));
        }
        if self.optional {
            entry.insert("optional".to_string(), serde_json::Value::Bool(true));
        }
        if self.tool {
            entry.insert("tool".to_string(), serde_json::Value::Bool(true));
        }
        (!entry.is_empty()).then_some(serde_json::Value::Object(entry))
    }
}

impl NextImporterDep {
    pub(crate) fn flags(&self) -> RecordedMetaFlags {
        match self {
            NextImporterDep::Specifier(_) => RecordedMetaFlags::default(),
            NextImporterDep::Named(dep) => {
                RecordedMetaFlags { injected: dep.injected, optional: dep.optional, tool: dep.tool }
            }
            NextImporterDep::Resolved(dep) => {
                RecordedMetaFlags { injected: dep.injected, optional: dep.optional, tool: dep.tool }
            }
        }
    }
}

fn resolved_map(
    deps: &NextImporterDeps,
    version: &impl Fn(&PkgName, &NextResolvedDep) -> ImporterDepVersion,
) -> ResolvedDependencyMap {
    deps.iter()
        .filter_map(|(alias, dep)| match dep {
            NextImporterDep::Resolved(dep) => Some((alias, dep.as_ref())),
            NextImporterDep::Specifier(_) | NextImporterDep::Named(_) => None,
        })
        .map(|(alias, dep)| {
            let spec = ResolvedDependencySpec {
                specifier: dep.specifier.clone(),
                version: version(alias, dep),
            };
            (alias.clone(), spec)
        })
        .collect()
}

/// What a specifier's version follows from: the `catalogs` section, the
/// injected packages' entries and the linked projects' importers.
#[derive(Clone, Copy)]
pub struct Implied<'a> {
    pub catalogs: Option<&'a CatalogSnapshots>,
    pub injected: &'a InjectedPaths,
    pub linked: &'a LinkedImporters,
}

impl Implied<'_> {
    /// The version `specifier` implies for `alias` in the importer `id`, if
    /// any.
    fn version(self, id: &str, alias: &PkgName, specifier: &str) -> Option<String> {
        implied_version(
            &alias.to_string(),
            specifier,
            |catalog, alias| {
                let entry = self.catalogs?.get(catalog)?.get(alias)?;
                Some((entry.specifier.clone(), entry.version.clone()))
            },
            |name| self.injected.get(name).map(String::as_str),
            |name| self.linked.get(name).map(|target| link_path(id, target)),
        )
    }
}

fn resolve_map(
    id: &str,
    map: &mut NextImporterDeps,
    implied: Implied<'_>,
) -> Result<(), NextFormatError> {
    for (alias, dep) in map.iter_mut() {
        let flags = dep.flags();
        let (specifier, peers) = match dep {
            NextImporterDep::Specifier(specifier) => (std::mem::take(specifier), None),
            NextImporterDep::Named(named) => {
                (std::mem::take(&mut named.specifier), named.peers.take())
            }
            NextImporterDep::Resolved(_) => continue,
        };
        let mut resolved = resolved(id, alias, specifier, implied)?;
        resolved.peers = peers;
        resolved.injected = flags.injected;
        resolved.optional = flags.optional;
        resolved.tool = flags.tool;
        *dep = NextImporterDep::Resolved(Box::new(resolved));
    }
    Ok(())
}

fn resolved(
    id: &str,
    alias: &PkgName,
    specifier: String,
    implied: Implied<'_>,
) -> Result<NextResolvedDep, NextFormatError> {
    let underivable = || NextFormatError::UnderivableVersion {
        importer: id.to_string(),
        name: alias.to_string(),
        specifier: specifier.clone(),
    };
    let version = implied
        .version(id, alias, &specifier)
        .ok_or_else(underivable)?
        .parse::<ImporterDepVersion>()
        .map_err(|_| underivable())?;
    Ok(NextResolvedDep {
        specifier,
        version,
        peers: None,
        injected: false,
        optional: false,
        tool: false,
    })
}

fn collapse(id: &str, alias: &PkgName, dep: &mut NextImporterDep, implied: Implied<'_>) {
    let flags = dep.flags();
    let NextImporterDep::Resolved(resolved) = dep else { return };
    let implied = implied.version(id, alias, &resolved.specifier);
    if implied.is_none_or(|implied| implied != resolved.version.to_string()) {
        return;
    }
    let specifier = std::mem::take(&mut resolved.specifier);
    *dep = match resolved.peers.take() {
        None if flags.is_empty() => NextImporterDep::Specifier(specifier),
        peers => NextImporterDep::Named(Box::new(NextNamedDep {
            specifier,
            peers,
            injected: flags.injected,
            optional: flags.optional,
            tool: flags.tool,
        })),
    };
}
