use crate::{
    model::{
        DependencyKind,
        RegistryDependency,
        RegistryVersion,
        ensure_not_cancelled,
    },
    preferences::{
        PreferredVersions,
        is_selectable,
    },
};
use cargo_util_schemas::index::{
    IndexPackage,
    RegistryDependency as IndexDependency,
};
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
};
use semver::{
    Version,
    VersionReq,
};
use std::collections::{
    BTreeMap,
    BTreeSet,
};

/// The source identifier `cargo` writes for a crates.io package. A crate is
/// locked against it when its dependency named crates.io or named no
/// registry from a dependent that came from crates.io, whichever registry
/// the replacement in `.cargo/config.toml` served it from.
pub const CRATES_IO_SOURCE: &str = "registry+https://github.com/rust-lang/crates.io-index";
const CRATES_IO_INDEX: &str = "https://github.com/rust-lang/crates.io-index";
const CRATES_IO_SPARSE_SOURCE: &str = "sparse+https://index.crates.io/";

/// The base URL of the crates.io sparse index: the registry a crate's
/// index file is fetched from when nothing else is configured.
pub const CRATES_IO_SPARSE_INDEX: &str = "https://index.crates.io";

/// Whether `index_url` addresses the crates.io sparse index.
#[must_use]
pub fn is_crates_io(index_url: &str) -> bool {
    index_url.trim_end_matches('/') == CRATES_IO_SPARSE_INDEX
}

/// Whether a `[patch.<key>]` table of a Cargo manifest replaces crates.io
/// crates: `crates-io`, or the URL of the crates.io git or sparse index.
#[must_use]
pub fn patches_crates_io(key: &str) -> bool {
    let url = key.trim_end_matches('/');
    key == "crates-io"
        || url == CRATES_IO_INDEX
        || url.strip_prefix("sparse+").is_some_and(is_crates_io)
}

/// The `source` identifier of a sparse registry, as `cargo` spells it in
/// `.cargo/config.toml` and in `Cargo.lock`.
#[must_use]
pub fn sparse_source(index_url: &str) -> String {
    format!("sparse+{}/", index_url.trim_end_matches('/'))
}

/// The source identifier of the registry `index_url` addresses, which is
/// what a dependency naming a registry is measured against. crates.io keeps
/// the canonical git identifier `cargo` itself writes even when the sparse
/// index served the metadata; every other registry is named by its sparse
/// index.
#[must_use]
pub fn registry_source(index_url: &str) -> String {
    if is_crates_io(index_url) { CRATES_IO_SOURCE.to_string() } else { sparse_source(index_url) }
}

#[must_use]
#[expect(
    clippy::literal_string_with_formatting_args,
    reason = "`{version}` is a marker in Cargo's `dl` URL template"
)]
pub fn download_url(template: &str, name: &str, version: &str, checksum: &str) -> String {
    const MARKERS: [&str; 5] =
        ["{crate}", "{version}", "{prefix}", "{lowerprefix}", "{sha256-checksum}"];
    if !MARKERS
        .iter()
        .any(|marker| template.contains(marker))
    {
        return format!("{}/{name}/{version}/download", template.trim_end_matches('/'));
    }
    template
        .replace("{crate}", name)
        .replace("{version}", version)
        .replace("{prefix}", &index_prefix(name))
        .replace("{lowerprefix}", &index_prefix(&name.to_ascii_lowercase()))
        .replace("{sha256-checksum}", checksum)
}

pub(crate) struct Registry {
    packages: BTreeMap<String, Vec<RegistryVersion>>,
    source: String,
}

impl Registry {
    pub(crate) fn new(index_files: &BTreeMap<String, String>, source: String) -> Result<Self> {
        Self::new_until(index_files, source, &|| false)
    }

    pub(crate) fn new_until(
        index_files: &BTreeMap<String, String>,
        source: String,
        should_cancel: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Self> {
        let mut registry = Self::empty(source);
        registry.add_entries_until(index_files, should_cancel)?;
        Ok(registry)
    }

    pub(crate) fn empty(source: String) -> Self {
        Self { packages: BTreeMap::new(), source }
    }

    pub(crate) fn add_entries_until(
        &mut self,
        index_files: &BTreeMap<String, String>,
        should_cancel: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<()> {
        for (name, contents) in index_files {
            ensure_not_cancelled(should_cancel)?;
            self.packages.insert(
                normalize_name(name),
                parse_index_file_until(name, contents, should_cancel)?,
            );
        }
        Ok(())
    }

    /// Reject a dependency that names a registry other than the one being
    /// resolved from. An entry without a registry is served by this one, and
    /// a registry that mirrors crates.io keeps the upstream spelling in the
    /// entries it copies.
    pub(crate) fn validate_dependency_source(&self, registry: Option<&str>) -> Result<()> {
        let Some(registry) = registry else { return Ok(()) };
        if serves_registry(&self.source, registry) {
            return Ok(());
        }
        Err(miette::miette!(
            "dependency from Cargo registry {registry:?} cannot be resolved from {:?}",
            self.source,
        ))
    }

    pub(crate) fn versions(&self, name: &str) -> Option<&[RegistryVersion]> {
        self.packages
            .get(&normalize_name(name))
            .map(Vec::as_slice)
    }

    /// Drop the preferred versions this registry does not offer, so no list
    /// is longer than the crate's index entry.
    pub(crate) fn retain_offered(&self, preferred_versions: &mut PreferredVersions) {
        preferred_versions.retain(|name, versions| {
            let offered = self
                .versions(name)
                .unwrap_or_default()
                .iter()
                .map(|version| &version.version)
                .collect::<BTreeSet<_>>();
            versions.retain(|version| offered.contains(version));
            !versions.is_empty()
        });
    }

    pub(crate) fn package(&self, name: &str) -> Result<&[RegistryVersion]> {
        self.versions(name)
            .ok_or_else(|| {
                miette::miette!("sparse index metadata for crate {name} was not fetched")
            })
    }
}

/// Return the newest stable, non-yanked version from a crates.io sparse-index entry.
pub fn latest_version(name: &str, index_file: &str) -> Result<String> {
    let registry = Registry::new(
        &BTreeMap::from([(name.to_string(), index_file.to_string())]),
        CRATES_IO_SOURCE.to_owned(),
    )?;
    registry
        .package(name)?
        .iter()
        .rev()
        .filter(|version| !version.yanked)
        .find(|version| version.version.pre.is_empty())
        .map(|version| version.version.to_string())
        .ok_or_else(|| miette::miette!("crate {name} has no stable, non-yanked version"))
}

/// The entries of `features` that version `version` of crate `name` does
/// not define, read from its sparse-index entry. A dependency declaration
/// that enables one of them cannot resolve to that version.
pub fn missing_features(
    name: &str,
    index_file: &str,
    version: &Version,
    features: &[String],
) -> Result<Vec<String>> {
    let registry = Registry::new(
        &BTreeMap::from([(name.to_string(), index_file.to_string())]),
        CRATES_IO_SOURCE.to_owned(),
    )?;
    let package = registry
        .package(name)?
        .iter()
        .find(|candidate| candidate.version == *version)
        .ok_or_else(|| miette::miette!("crate {name} has no version {version} in its index"))?;
    Ok(crate::features::missing_features(package, features)
        .into_iter()
        .map(str::to_string)
        .collect())
}

/// One release of a crate, read from its sparse-index entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexRelease {
    pub version: Version,
    /// The checksum of the release's `.crate` archive.
    pub checksum: String,
    /// When the release was published. `None` when the registry does not
    /// record it.
    pub pubtime: Option<jiff::Timestamp>,
}

/// The non-yanked releases in a sparse-index entry that `requirement`
/// accepts, newest first. Without a requirement, the stable releases, or
/// every release when the crate has no stable one.
pub fn matching_releases(
    name: &str,
    index_file: &str,
    requirement: Option<&VersionReq>,
) -> Result<Vec<IndexRelease>> {
    let registry = Registry::new(
        &BTreeMap::from([(name.to_string(), index_file.to_string())]),
        CRATES_IO_SOURCE.to_owned(),
    )?;
    Ok(accepted_versions(registry.package(name)?, requirement).map(index_release).collect())
}

fn index_release(version: &RegistryVersion) -> IndexRelease {
    IndexRelease {
        version: version.version.clone(),
        checksum: version.checksum.clone(),
        pubtime: version.pubtime,
    }
}

/// The release of crate `name` at exactly `version`, yanked or not.
pub fn exact_release(
    name: &str,
    index_file: &str,
    version: &Version,
) -> Result<Option<IndexRelease>> {
    let registry = Registry::new(
        &BTreeMap::from([(name.to_string(), index_file.to_string())]),
        CRATES_IO_SOURCE.to_owned(),
    )?;
    Ok(registry
        .package(name)?
        .iter()
        .find(|release| release.version == *version)
        .map(index_release))
}

/// The newest of [`matching_releases`].
pub fn latest_matching_version(
    name: &str,
    index_file: &str,
    requirement: Option<&VersionReq>,
) -> Result<Option<Version>> {
    let registry = Registry::new(
        &BTreeMap::from([(name.to_string(), index_file.to_string())]),
        CRATES_IO_SOURCE.to_owned(),
    )?;
    Ok(accepted_versions(registry.package(name)?, requirement)
        .next()
        .map(|version| version.version.clone()))
}

/// The versions [`matching_releases`] lists, newest first.
fn accepted_versions<'a>(
    versions: &'a [RegistryVersion],
    requirement: Option<&'a VersionReq>,
) -> impl Iterator<Item = &'a RegistryVersion> {
    let offered = |version: &&RegistryVersion| !version.yanked;
    let only_stable = requirement.is_none()
        && versions
            .iter()
            .rev()
            .filter(offered)
            .any(|version| version.version.pre.is_empty());
    versions
        .iter()
        .rev()
        .filter(offered)
        .filter(move |version| match requirement {
            Some(req) => req.matches(&version.version),
            None => !only_stable || version.version.pre.is_empty(),
        })
}

fn parse_index_file_until(
    name: &str,
    contents: &str,
    should_cancel: &(dyn Fn() -> bool + Send + Sync),
) -> Result<Vec<RegistryVersion>> {
    let mut versions = Vec::new();
    for (line_index, line) in contents.lines().enumerate() {
        ensure_not_cancelled(should_cancel)?;
        let package: IndexPackage<'_> = serde_json::from_str(line)
            .into_diagnostic()
            .wrap_err_with(|| format!("parse sparse index entry {name}:{}", line_index + 1))?;
        if let Some(version) = registry_version_from_index(package)? {
            versions.push(version);
        }
    }
    versions.sort_by(|left, right| left.version.cmp(&right.version));
    Ok(versions)
}

fn registry_version_from_index(package: IndexPackage<'_>) -> Result<Option<RegistryVersion>> {
    if package.v.is_some_and(|version| version > 3) {
        return Ok(None);
    }
    let dependencies = package.deps
        .into_iter()
        .map(registry_dependency_from_index)
        .collect::<Result<Vec<_>>>()?;
    let mut features: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, values) in package.features.into_iter().chain(package.features2.unwrap_or_default())
    {
        features
            .entry(name.into_owned())
            .or_default()
            .extend(values.into_iter().map(std::borrow::Cow::into_owned));
    }
    // `cargo-util-schemas` parses with its own `jiff` major. A pubtime has
    // whole seconds.
    let pubtime = match package.pubtime {
        Some(pubtime) => Some(
            jiff::Timestamp::from_second(pubtime.as_second())
                .into_diagnostic()
                .wrap_err("convert the publish time")?,
        ),
        None => None,
    };
    Ok(Some(RegistryVersion {
        version: package.vers,
        dependencies,
        features,
        checksum: package.cksum,
        yanked: package.yanked.unwrap_or(false),
        pubtime,
    }))
}

fn registry_dependency_from_index(dependency: IndexDependency<'_>) -> Result<RegistryDependency> {
    let alias = dependency.name.into_owned();
    let name =
        dependency.package.map(std::borrow::Cow::into_owned).unwrap_or_else(|| alias.clone());
    let requirement = VersionReq::parse(&dependency.req)
        .into_diagnostic()
        .wrap_err_with(|| format!("parse requirement for {name}"))?;
    Ok(RegistryDependency {
        alias,
        name,
        requirement,
        kind: DependencyKind::from_raw(dependency.kind.as_deref()),
        registry: dependency.registry.map(std::borrow::Cow::into_owned),
        optional: dependency.optional,
        default_features: dependency.default_features,
        features: dependency.features
            .into_iter()
            .map(std::borrow::Cow::into_owned)
            .collect(),
    })
}

/// The compatibility lines `requirement` is met on, oldest first, each
/// paired with the newest [selectable](is_selectable) version on it.
///
/// `cargo` lets semver-incompatible versions of a crate coexist, so a
/// requirement spanning several lines may be met on any one of them.
pub(crate) fn matching_lines_with_preferences(
    versions: &[RegistryVersion],
    requirement: &VersionReq,
    name: &str,
    preferred_versions: &PreferredVersions,
) -> Vec<(String, Version)> {
    // Ascending, so the last version recorded for a line is its newest.
    let newest = matching_versions(versions, requirement, name, preferred_versions)
        .map(|version| (compatibility_line(&version.version), version.version.clone()))
        .collect::<BTreeMap<_, _>>();
    let mut lines = newest.into_iter().collect::<Vec<_>>();
    lines.sort_by(|left, right| left.1.cmp(&right.1));
    lines
}

/// The [selectable](is_selectable) versions that meet `requirement`.
pub(crate) fn matching_versions<'a>(
    versions: &'a [RegistryVersion],
    requirement: &'a VersionReq,
    name: &'a str,
    preferred_versions: &'a PreferredVersions,
) -> impl DoubleEndedIterator<Item = &'a RegistryVersion> {
    versions
        .iter()
        .filter(move |version| {
            is_selectable(preferred_versions, name, version)
                && requirement.matches(&version.version)
        })
}

/// Whether the registry `source` names serves crates of `registry`: its own,
/// or crates.io's, which a configured index mirrors.
#[must_use]
pub fn serves_registry(source: &str, registry: &str) -> bool {
    is_crates_io_source(registry) || same_registry(registry, source)
}

pub(crate) fn is_crates_io_source(registry: &str) -> bool {
    matches!(registry, CRATES_IO_SOURCE | CRATES_IO_INDEX | CRATES_IO_SPARSE_SOURCE)
}

fn same_registry(left: &str, right: &str) -> bool {
    strip_source_kind(left) == strip_source_kind(right)
}

fn strip_source_kind(url: &str) -> &str {
    url.strip_prefix("sparse+")
        .or_else(|| url.strip_prefix("registry+"))
        .unwrap_or(url)
        .trim_end_matches('/')
}

pub(crate) fn compatibility_line(version: &Version) -> String {
    if version.major != 0 {
        version.major.to_string()
    } else if version.minor != 0 {
        format!("0.{}", version.minor)
    } else {
        format!("0.0.{}", version.patch)
    }
}

fn normalize_name(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// The directory part of a crate's sparse-index path, in the name's own
/// case: `1`, `2`, `3/<first letter>`, or `<first two>/<next two>`.
#[must_use]
pub fn index_prefix(name: &str) -> String {
    match name.len() {
        1 => "1".to_string(),
        2 => "2".to_string(),
        3 => format!("3/{}", &name[..1]),
        _ => format!("{}/{}", &name[..2], &name[2..4]),
    }
}
