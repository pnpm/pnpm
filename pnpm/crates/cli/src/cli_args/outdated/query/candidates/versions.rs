use super::super::OutdatedDisplayVersions;
use node_semver::Version;
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::DependencyGroup;
use pnpm_tool_protocol::registry_tool_comparison_version;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComparableVersion {
    pub(super) version: Version,
    published: Option<String>,
}

impl From<Version> for ComparableVersion {
    fn from(version: Version) -> Self {
        Self { version, published: None }
    }
}

impl ComparableVersion {
    pub(super) fn tool(text: &str) -> Option<Self> {
        let comparison = registry_tool_comparison_version(text);
        let version = comparison.parse().ok()?;
        let published = (comparison != text).then(|| text.to_string());
        Some(Self { version, published })
    }

    pub(super) fn display_versions(&self, target: &Self) -> Option<Box<OutdatedDisplayVersions>> {
        if self.published.is_none() && target.published.is_none() {
            return None;
        }
        let current = self.published.clone().unwrap_or_else(|| self.version.to_string());
        Some(Box::new(OutdatedDisplayVersions {
            wanted: current.clone(),
            current,
            target: target.published.clone().unwrap_or_else(|| target.version.to_string()),
        }))
    }
}

/// The version the importer records for each direct dependency in
/// `include_direct`, or `None` when its resolution names no registry version.
pub(crate) fn current_versions_from_importer(
    lockfile: Option<&Lockfile>,
    importer_id: &str,
    include_direct: &[DependencyGroup],
) -> HashMap<String, Option<ComparableVersion>> {
    let mut map = HashMap::new();
    let Some(importer) = lockfile.and_then(|lockfile| lockfile.importers.get(importer_id)) else {
        return map;
    };
    for (name, spec) in importer.dependencies_by_groups(include_direct.iter().copied()) {
        map.insert(name.to_string(), registry_version(spec));
    }
    map
}

fn registry_version(spec: &pnpm_lockfile::ResolvedDependencySpec) -> Option<ComparableVersion> {
    let ver = spec.version.ver_peer()?;
    // A registry tool's version part names the tool before its version.
    if let Some((_, version)) = ver.registry_tool() {
        return ComparableVersion::tool(version);
    }
    if let Some(version) = ver.crate_version() {
        return version
            .parse::<Version>()
            .ok()
            .map(Into::into);
    }
    ver.version_semver()
        .or_else(|| ver.registry_qualified().map(|(_, version)| version))
        .cloned()
        .map(Into::into)
}
