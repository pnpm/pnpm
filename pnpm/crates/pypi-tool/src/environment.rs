//! The environment of a tool as the lockfile records it.
//!
//! - The tool and each distribution its environment can need have a
//!   `<name>@pypi:<version>` entry of `packages`, whose resolution is the
//!   wheels pinned for that release.
//! - The tool's snapshot lists the other distributions as its
//!   `dependencies`. They are the whole environment: a distribution's own
//!   snapshot lists the environment it has as a tool, or nothing.
//! - The tool's entry records the Python release series as
//!   `engines.python`.
//!
//! An entry is shared by every tool whose environment holds that release,
//! so it pins the wheels of all of them. An install takes the wheel its
//! interpreter accepts, by the wheel's file name.

use crate::wheel::wheel_resolution;
use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_lockfile::{
    Lockfile,
    PackageKey,
    PackageMetadata,
    Prefix,
    ProjectSnapshot,
    PypiResolution,
    SnapshotDepRef,
    SnapshotEntry,
};
use pnpm_tool_protocol::PYPI_PROTOCOL;
use serde::{
    Deserialize,
    Serialize,
};
use std::collections::{
    BTreeMap,
    HashMap,
    HashSet,
};

/// The key of `engines` that records the Python release series of a tool.
pub const PYTHON_ENGINE: &str = "python";

/// A release in a tool's environment, with the wheels pinned for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PypiDistribution {
    /// The normalized name of the distribution.
    pub name: String,
    pub version: String,
    pub wheels: Vec<PypiResolution>,
}

/// What a tool is installed from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PypiEnvironment {
    /// The Python release series the environment is created with, such as
    /// `3.13`.
    pub python: String,
    /// The tool, and every distribution it can need on a platform it is
    /// locked for. An interpreter installs the ones its markers select.
    pub distributions: Vec<PypiDistribution>,
}

/// The lockfile does not record the environment of a Python tool.
#[derive(Debug, Display, Error, Diagnostic)]
#[diagnostic(code(ERR_PNPM_PYPI_TOOL_LOCKFILE))]
pub enum PypiLockfileError {
    #[display("The lockfile has no entry for the Python distribution {key}")]
    MissingEntry { key: String },
    #[display("The lockfile entry {key} is not a Python distribution")]
    NotADistribution { key: String },
    #[display("The lockfile records no Python version for the tool {key}")]
    MissingPython { key: String },
}

impl PypiEnvironment {
    /// The environment `packages` and `snapshot` record for the tool `key`.
    pub fn of_locked(
        key: &PackageKey,
        packages: &HashMap<PackageKey, PackageMetadata>,
        snapshot: Option<&SnapshotEntry>,
    ) -> Result<Self, PypiLockfileError> {
        let key = key.without_peer();
        let metadata = locked_entry(&key, packages)?;
        let python = metadata.engines
            .as_ref()
            .and_then(|engines| engines.get(PYTHON_ENGINE))
            .ok_or_else(|| PypiLockfileError::MissingPython { key: key.to_string() })?
            .clone();
        let mut distributions = vec![locked_distribution(&key, packages)?];
        let dependencies = snapshot.and_then(|snapshot| snapshot.dependencies.as_ref());
        let mut dependencies = dependencies
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        dependencies.sort_by_key(|(alias, _)| alias.to_string());
        for (alias, reference) in dependencies {
            let dependency = reference
                .resolve(alias)
                .ok_or_else(|| PypiLockfileError::NotADistribution { key: alias.to_string() })?;
            distributions.push(locked_distribution(&dependency.without_peer(), packages)?);
        }
        Ok(Self { python, distributions })
    }

    /// The wheels pinned for the tool `name` at `version` itself.
    #[must_use]
    pub fn tool_wheels(&self, name: &str, version: &str) -> &[PypiResolution] {
        self.distributions
            .iter()
            .filter(|distribution| distribution.name == name)
            .find(|distribution| distribution.version == version)
            .map_or_default(|distribution| distribution.wheels.as_slice())
    }
}

fn locked_entry<'a>(
    key: &PackageKey,
    packages: &'a HashMap<PackageKey, PackageMetadata>,
) -> Result<&'a PackageMetadata, PypiLockfileError> {
    packages
        .get(key)
        .ok_or_else(|| PypiLockfileError::MissingEntry { key: key.to_string() })
}

fn locked_distribution(
    key: &PackageKey,
    packages: &HashMap<PackageKey, PackageMetadata>,
) -> Result<PypiDistribution, PypiLockfileError> {
    let not_a_distribution = || PypiLockfileError::NotADistribution { key: key.to_string() };
    let version = key.suffix.pypi_version().ok_or_else(not_a_distribution)?;
    let wheels =
        locked_entry(key, packages)?.resolution.pypi_wheels().ok_or_else(not_a_distribution)?;
    Ok(PypiDistribution {
        name: key.name.to_string(),
        version: version.to_string(),
        wheels: wheels.into_iter().cloned().collect(),
    })
}

/// The key of the entry of `distribution`, or `None` for a name or a
/// version no key spells.
fn distribution_key(distribution: &PypiDistribution) -> Option<PackageKey> {
    format!("{}@{PYPI_PROTOCOL}{}", distribution.name, distribution.version).parse().ok()
}

/// The `pypi:` snapshots `importers` depend on, which are the tools. Any
/// other `pypi:` snapshot is a distribution of a tool's environment.
#[must_use]
pub fn tool_keys(importers: &HashMap<String, ProjectSnapshot>) -> HashSet<PackageKey> {
    importers
        .values()
        .flat_map(ProjectSnapshot::direct_edges)
        .filter_map(|(alias, dependency, _)| dependency.version.resolved_key(alias))
        .filter(|key| key.suffix.prefix() == Prefix::Pypi)
        .collect()
}

/// Record the environment of every Python tool of `lockfile`: the entries
/// and the snapshots of its distributions, and the tool's `dependencies`.
///
/// `resolved` are the environments this install resolved. Any other tool
/// keeps the environment `prior` records for it.
pub fn record_environments(
    lockfile: &mut Lockfile,
    resolved: &HashMap<PackageKey, PypiEnvironment>,
    prior: Option<&Lockfile>,
) -> Result<(), PypiLockfileError> {
    let mut tools = tool_keys(&lockfile.importers).into_iter().collect::<Vec<_>>();
    if tools.is_empty() {
        return Ok(());
    }
    tools.sort_by_key(ToString::to_string);
    let snapshots = lockfile.snapshots.get_or_insert_default();
    let mut wheels = BTreeMap::<String, (PackageKey, Vec<PypiResolution>)>::new();
    for tool in &tools {
        let environment = match resolved.get(tool) {
            Some(environment) => environment.clone(),
            None => prior_environment(tool, prior)?,
        };
        let mut dependencies = HashMap::new();
        for distribution in &environment.distributions {
            let key = distribution_key(distribution)
                .ok_or_else(|| PypiLockfileError::NotADistribution {
                    key: distribution.name.clone(),
                })?;
            if key != *tool {
                dependencies.insert(key.name.clone(), SnapshotDepRef::Plain(key.suffix.clone()));
            }
            wheels
                .entry(key.to_string())
                .or_insert_with(|| (key, Vec::new()))
                .1
                .extend(distribution.wheels.iter().cloned());
        }
        snapshots.entry(tool.clone()).or_default().dependencies =
            (!dependencies.is_empty()).then_some(dependencies);
    }
    let packages = lockfile.packages.get_or_insert_default();
    for (key, pinned) in wheels.into_values() {
        snapshots.entry(key.clone()).or_default();
        record_wheels(packages, key, pinned)?;
    }
    Ok(())
}

/// Leave every `pypi:` snapshot of `lockfile` that is no tool with what a
/// distribution records, which is its wheels. A tool that the importers
/// stopped depending on stays in the lockfile while the environment of
/// another tool holds it, and its own environment is then unreachable.
pub fn demote_removed_tools(lockfile: &mut Lockfile) {
    let Some(snapshots) = lockfile.snapshots.as_mut() else { return };
    let mut distributions = snapshots
        .iter_mut()
        .filter(|(key, _)| key.suffix.prefix() == Prefix::Pypi)
        .peekable();
    if distributions.peek().is_none() {
        return;
    }
    let tools = tool_keys(&lockfile.importers);
    for (key, snapshot) in distributions.filter(|(key, _)| !tools.contains(*key)) {
        snapshot.dependencies = None;
        if let Some(metadata) = lockfile.packages
            .as_mut()
            .and_then(|packages| packages.get_mut(key))
        {
            metadata.engines = None;
            metadata.has_bin = None;
        }
    }
}

fn prior_environment(
    tool: &PackageKey,
    prior: Option<&Lockfile>,
) -> Result<PypiEnvironment, PypiLockfileError> {
    let missing = || PypiLockfileError::MissingEntry { key: tool.to_string() };
    let prior = prior.ok_or_else(missing)?;
    let packages = prior.packages.as_ref().ok_or_else(missing)?;
    let snapshot = prior.snapshots
        .as_ref()
        .and_then(|snapshots| snapshots.get(tool));
    PypiEnvironment::of_locked(tool, packages, snapshot)
}

/// Add `pinned` to the wheels the entry `key` pins, or make the entry.
fn record_wheels(
    packages: &mut HashMap<PackageKey, PackageMetadata>,
    key: PackageKey,
    mut pinned: Vec<PypiResolution>,
) -> Result<(), PypiLockfileError> {
    let not_a_distribution = || PypiLockfileError::NotADistribution { key: key.to_string() };
    if let Some(metadata) = packages.get_mut(&key) {
        let recorded = metadata.resolution.pypi_wheels().ok_or_else(not_a_distribution)?;
        pinned.extend(recorded.into_iter().cloned());
        metadata.resolution = wheel_resolution(pinned).ok_or_else(not_a_distribution)?;
        return Ok(());
    }
    let resolution = wheel_resolution(pinned).ok_or_else(not_a_distribution)?;
    packages.insert(key, distribution_metadata(resolution));
    Ok(())
}

fn distribution_metadata(resolution: pnpm_lockfile::LockfileResolution) -> PackageMetadata {
    PackageMetadata {
        resolution,
        version: None,
        engines: None,
        cpu: None,
        os: None,
        libc: None,
        deprecated: None,
        has_bin: None,
        prepare: None,
        bundled_dependencies: None,
        peer_dependencies: None,
        peer_dependencies_meta: None,
        specifiers: None,
    }
}

#[cfg(test)]
mod tests;
