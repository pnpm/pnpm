//! The next format's importers, with references without groups.

use super::{
    Explicit,
    snapshots::Snapshots,
};
use crate::{
    ImporterDepVersion,
    PkgName,
    PkgVerPeer,
    ProjectSnapshot,
    ResolvedDependencyMap,
    ResolvedDependencySpec,
    next_format::{
        NextImporter,
        NextImporterDep,
        NextImporterDeps,
        NextResolvedDep,
        importer::runtime_spelled,
    },
};
use std::collections::HashMap;

/// The importer with its versions' groups dropped. A reference the importer's
/// scope does not select names its snapshot by its bindings.
pub(super) fn next_importer(
    id: &str,
    importer: &ProjectSnapshot,
    explicit: &Explicit,
    snapshots: &Snapshots<'_>,
) -> NextImporter {
    let recorded = importer.recorded_dependencies_meta(importer.dependencies_meta.as_ref());
    let convert = |map: &Option<ResolvedDependencyMap>| -> Option<NextImporterDeps> {
        map.as_ref()
            .map(|map| {
                map.iter()
                    .map(|(alias, spec)| {
                        let dep = NextResolvedDep {
                            injected: meta_flag(recorded.as_ref(), alias, "injected"),
                            optional: meta_flag(recorded.as_ref(), alias, "optional"),
                            tool: meta_flag(recorded.as_ref(), alias, "tool"),
                            ..next_dep(id, alias, spec, explicit, snapshots)
                        };
                        (alias.clone(), NextImporterDep::Resolved(Box::new(dep)))
                    })
                    .collect()
            })
    };
    NextImporter {
        name: None,
        dependencies: convert(&importer.dependencies),
        dev_dependencies: convert(&importer.dev_dependencies),
        optional_dependencies: convert(&importer.optional_dependencies),
        publish_directory: importer.publish_directory.clone(),
        link_directory: importer.link_directory,
    }
}

fn meta_flag(recorded: Option<&serde_json::Value>, alias: &PkgName, flag: &str) -> bool {
    recorded
        .and_then(|recorded| recorded.get(alias.to_string()))
        .and_then(|entry| entry.get(flag))
        .is_some()
}

fn next_dep(
    id: &str,
    alias: &PkgName,
    spec: &ResolvedDependencySpec,
    explicit: &Explicit,
    snapshots: &Snapshots<'_>,
) -> NextResolvedDep {
    let peers = explicit
        .has_importer_reference(id, alias)
        .then(|| spec.version.resolved_key(alias))
        .flatten()
        .and_then(|target| snapshots.naming_bindings(&target));
    NextResolvedDep {
        specifier: runtime_spelled(spec.specifier.clone()),
        version: importer_version_without_groups(&spec.version),
        peers,
        injected: false,
        optional: false,
        tool: false,
    }
}

pub(in crate::next_format) fn importer_dependencies(
    importer: &ProjectSnapshot,
) -> impl Iterator<Item = (&PkgName, &ResolvedDependencySpec)> {
    [&importer.dependencies, &importer.dev_dependencies, &importer.optional_dependencies]
        .into_iter()
        .flatten()
        .flat_map(ResolvedDependencyMap::iter)
}

pub(super) fn importer_version_without_groups(version: &ImporterDepVersion) -> ImporterDepVersion {
    match version {
        ImporterDepVersion::Regular(version) => ImporterDepVersion::Regular(version.without_peer()),
        ImporterDepVersion::Alias(key) => ImporterDepVersion::Alias(key.without_peer()),
        ImporterDepVersion::File(payload) => {
            ImporterDepVersion::File(match format!("file:{payload}").parse::<PkgVerPeer>() {
                Ok(version) => version
                    .without_peer()
                    .to_string()
                    .strip_prefix("file:")
                    .map(str::to_string)
                    .unwrap_or_else(|| payload.clone()),
                Err(_) => payload.clone(),
            })
        }
        ImporterDepVersion::Link(path) => ImporterDepVersion::Link(path.clone()),
    }
}

pub(super) fn non_empty<Key, Value>(map: HashMap<Key, Value>) -> Option<HashMap<Key, Value>> {
    (!map.is_empty()).then_some(map)
}
