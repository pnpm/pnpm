//! Enumerate the package groups installed under the global packages
//! directory and the details needed to list, update, and remove them.

use crate::read_project_manifest;
use pnpm_cmd_shim::{
    Command,
    FsReadDir,
    FsReadFile,
    FsWalkFiles,
    Host,
    PackageBinSource,
    get_bins_from_package_manifest,
};
use pnpm_fs::is_symlink_or_junction;
use pnpm_package_manifest::{
    PROJECT_MANIFEST_BASENAMES,
    PackageManifestError,
    installed_dependency_dir,
    parse_project_manifest,
};
use pnpm_package_name::is_valid_dependency_alias;
use serde_json::Value;
use std::{
    collections::{
        BTreeSet,
        HashMap,
    },
    fs::DirEntry,
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
    time::{
        Duration,
        SystemTime,
    },
};

/// A single global install group: a hash symlink pointing at an install
/// directory whose manifest lists one or more direct dependencies.
#[derive(Debug, Clone)]
pub struct GlobalPackageInfo {
    pub hash: String,
    pub install_dir: PathBuf,
    /// The `(alias, spec)` pairs from the install dir's manifest
    /// `dependencies`.
    pub dependencies: Vec<(String, String)>,
}

impl GlobalPackageInfo {
    /// Whether `alias` is one of this group's direct dependencies.
    #[must_use]
    pub fn has_alias(&self, alias: &str) -> bool {
        self.dependencies
            .iter()
            .any(|(name, _)| name == alias)
    }

    /// The direct-dependency aliases of this group.
    #[must_use]
    pub fn aliases(&self) -> Vec<String> {
        self.dependencies
            .iter()
            .map(|(name, _)| name.clone())
            .collect()
    }
}

/// One installed dependency of a group, with its resolved version and
/// parsed manifest.
#[derive(Debug, Clone)]
pub struct InstalledGlobalPackage {
    pub alias: String,
    pub version: String,
    pub manifest: Value,
}

/// Scan `global_dir` for installed package groups.
///
/// A missing directory yields an empty list; any other read error (e.g.
/// permission denied) is surfaced so callers don't mistake an unreadable
/// global dir for "no global packages."
pub fn scan_global_packages(global_dir: &Path) -> io::Result<Vec<GlobalPackageInfo>> {
    let entries = match std::fs::read_dir(global_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut result = Vec::new();
    for entry in entries.flatten() {
        let link_path = entry.path();
        let Ok(true) = is_symlink_or_junction(&link_path) else {
            continue;
        };
        let Ok(install_dir) = std::fs::canonicalize(&link_path) else { continue };
        let Some(manifest) = read_project_manifest(&install_dir) else { continue };
        let dependencies = dependencies_of(&manifest);
        if dependencies.is_empty() {
            continue;
        }
        result.push(GlobalPackageInfo {
            hash: entry
                .file_name()
                .to_string_lossy()
                .into_owned(),
            install_dir,
            dependencies,
        });
    }
    Ok(result)
}

/// Find the group that contains `alias`, if any.
pub fn find_global_package(
    global_dir: &Path,
    alias: &str,
) -> io::Result<Option<GlobalPackageInfo>> {
    Ok(scan_global_packages(global_dir)?
        .into_iter()
        .find(|pkg| pkg.has_alias(alias)))
}

/// Read the installed details (alias, version, manifest) for every direct
/// dependency of `info`.
#[must_use]
pub fn get_global_package_details(info: &GlobalPackageInfo) -> Vec<InstalledGlobalPackage> {
    installed_packages(&info.install_dir, &info.dependencies)
}

/// The installed version of each direct dependency of the group installed at
/// `install_dir`, by alias.
#[must_use]
pub fn installed_versions(install_dir: &Path) -> HashMap<String, String> {
    installed_packages(install_dir, &read_direct_dependencies(install_dir))
        .into_iter()
        .map(|installed| (installed.alias, installed.version))
        .collect()
}

fn installed_packages(
    install_dir: &Path,
    dependencies: &[(String, String)],
) -> Vec<InstalledGlobalPackage> {
    let modules_dir = install_dir.join("node_modules");
    dependencies
        .iter()
        .filter_map(|(alias, _)| {
            let manifest = read_project_manifest(&installed_dependency_dir(&modules_dir, alias))?;
            let version = manifest
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            Some(InstalledGlobalPackage { alias: alias.clone(), version, manifest })
        })
        .collect()
}

/// The bins installed by a group, including their executable paths.
///
/// A group whose `node_modules` is wholly absent owns no bins, and neither
/// does a declared dependency whose directory under `node_modules` is absent,
/// a link left dangling by a pruned store included: no bin can resolve
/// through a directory that is not there. Every dependency directory that
/// does exist must hold a readable, valid manifest: returning a partial set
/// would make destructive callers mistake unknown ownership for an unowned
/// bin.
pub fn get_installed_bins(info: &GlobalPackageInfo) -> Result<Vec<Command>, PackageManifestError> {
    get_installed_bins_with_fs::<Host>(info)
}

/// The bin names installed by a group (deduplicated). See [`get_installed_bins`].
pub fn get_installed_bin_names(
    info: &GlobalPackageInfo,
) -> Result<Vec<String>, PackageManifestError> {
    get_installed_bin_names_with_fs::<Host>(info)
}

fn get_installed_bin_names_with_fs<Sys>(
    info: &GlobalPackageInfo,
) -> Result<Vec<String>, PackageManifestError>
where
    Sys: FsReadFile + FsWalkFiles + FsReadDir,
{
    Ok(get_installed_bins_with_fs::<Sys>(info)?
        .into_iter()
        .map(|bin| bin.name)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

fn get_installed_bins_with_fs<Sys>(
    info: &GlobalPackageInfo,
) -> Result<Vec<Command>, PackageManifestError>
where
    Sys: FsReadFile + FsWalkFiles + FsReadDir,
{
    let modules_dir = info.install_dir.join("node_modules");
    if !dir_exists::<Sys>(&modules_dir)? {
        return Ok(Vec::new());
    }
    let mut bins = Vec::new();
    for (alias, _) in &info.dependencies {
        let dep_dir = installed_dependency_dir(&modules_dir, alias);
        let Some(manifest) = read_installed_package_manifest_with_fs::<Sys>(&dep_dir)? else {
            continue;
        };
        bins.extend(get_bins_from_package_manifest::<Sys>(&manifest, &dep_dir));
    }
    Ok(bins)
}

fn read_installed_package_manifest_with_fs<Sys>(
    package_dir: &Path,
) -> Result<Option<Value>, PackageManifestError>
where
    Sys: FsReadFile + FsReadDir,
{
    for basename in PROJECT_MANIFEST_BASENAMES {
        let path = package_dir.join(basename);
        let bytes = match Sys::read_file(&path) {
            Ok(bytes) => bytes,
            Err(source) if source.kind() == io::ErrorKind::NotFound => continue,
            Err(_) if !dir_exists::<Sys>(package_dir)? => return Ok(None),
            Err(source) => return Err(PackageManifestError::Read { path, source }),
        };
        let contents = std::str::from_utf8(&bytes)
            .map_err(|source| PackageManifestError::Read {
                path: path.clone(),
                source: io::Error::new(io::ErrorKind::InvalidData, source),
            })?;
        return parse_project_manifest(&path, contents).map(Some);
    }

    if !dir_exists::<Sys>(package_dir)? {
        return Ok(None);
    }
    Err(PackageManifestError::Read {
        path: package_dir.join("package.json"),
        source: io::Error::from(io::ErrorKind::NotFound),
    })
}

/// Whether `dir` is there to be listed. Only `NotFound` reads as absent;
/// every other error surfaces, so unreadable ownership is never mistaken
/// for unowned. Probing through the capability rather than `std::fs` keeps
/// a fake that models a readable tree on the per-manifest paths.
fn dir_exists<Sys: FsReadDir>(dir: &Path) -> Result<bool, PackageManifestError> {
    match Sys::read_dir(dir).map(|_| ()) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(PackageManifestError::Read { path: dir.to_path_buf(), source }),
    }
}

/// Read the directly-installed packages of an install directory as
/// [`PackageBinSource`]s for bin linking / conflict checks.
#[must_use]
pub fn read_installed_packages(install_dir: &Path) -> Vec<PackageBinSource> {
    let Some(manifest) = read_project_manifest(install_dir) else { return Vec::new() };
    let modules_dir = install_dir.join("node_modules");
    dependencies_of(&manifest)
        .into_iter()
        .filter_map(|(alias, _)| {
            let location = installed_dependency_dir(&modules_dir, &alias);
            let dep_manifest = read_project_manifest(&location)?;
            Some(PackageBinSource::new(location, Arc::new(dep_manifest)))
        })
        .collect()
}

/// The validated direct-dependency aliases of an install directory's
/// manifest. A downloaded runtime pinned via `devEngines.runtime` /
/// `engines.runtime` is reified into a dependency alias when the manifest
/// is read, so it is included alongside regular dependencies.
#[must_use]
pub fn read_direct_dependency_aliases(install_dir: &Path) -> Vec<String> {
    read_direct_dependencies(install_dir)
        .into_iter()
        .map(|(alias, _)| alias)
        .collect()
}

/// The validated `(alias, spec)` pairs of an install directory's direct
/// dependencies. Runtime dependencies retain their `runtime:` protocol so
/// callers can distinguish them from same-named registry packages.
#[must_use]
pub fn read_direct_dependencies(install_dir: &Path) -> Vec<(String, String)> {
    let Some(manifest) = read_project_manifest(install_dir) else { return Vec::new() };
    dependencies_of(&manifest)
}

/// Remove install directories under `global_dir` that no hash symlink
/// points at.
pub fn clean_orphaned_install_dirs(global_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(global_dir) else { return };
    let entries: Vec<_> = entries.flatten().collect();
    let referenced = symlink_targets(&entries);

    let now = SystemTime::now();
    for entry in &entries {
        if is_orphaned_install_dir(entry, &referenced, now) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The canonical install directories the hash symlinks among `entries`
/// point at.
fn symlink_targets(entries: &[DirEntry]) -> BTreeSet<PathBuf> {
    let mut referenced = BTreeSet::new();
    for entry in entries {
        let path = entry.path();
        let Ok(true) = is_symlink_or_junction(&path) else {
            continue;
        };
        if let Ok(real) = std::fs::canonicalize(path) {
            referenced.insert(real);
        }
    }
    referenced
}

/// A 5-minute safety window keeps a concurrent install that has created its
/// directory but not yet its symlink out of the orphan set.
fn is_orphaned_install_dir(
    entry: &DirEntry,
    referenced: &BTreeSet<PathBuf>,
    now: SystemTime,
) -> bool {
    const SAFETY_WINDOW: Duration = Duration::from_mins(5);
    let Ok(file_type) = entry.file_type() else { return false };
    if !file_type.is_dir() {
        return false;
    }
    let dir_path = entry.path();
    let Ok(canonical) = std::fs::canonicalize(&dir_path) else { return false };
    !referenced.contains(&canonical) && !recently_created(&dir_path, now, SAFETY_WINDOW)
}

fn recently_created(dir_path: &Path, now: SystemTime, window: Duration) -> bool {
    let Ok(metadata) = std::fs::metadata(dir_path) else { return true };
    // Use max(created, modified) as the dir's age, the closest portable
    // proxies std exposes for birthtime / ctime.
    let created = metadata.created().ok();
    let modified = metadata.modified().ok();
    let newest = [created, modified]
        .into_iter()
        .flatten()
        .max();
    match newest {
        Some(time) => now
            .duration_since(time)
            .map_or(true, |age| age < window),
        None => true,
    }
}

/// Read the `dependencies` and `devDependencies` maps of a global group
/// manifest as `(alias, spec)` pairs, dropping any alias that isn't a valid
/// npm package name. A group saves a registry tool to `devDependencies`, the
/// only group such a tool may be in.
///
/// The aliases become directory names under `node_modules` at every
/// downstream join site (list, conflict-check, remove, update), so a
/// tampered group `package.json` could otherwise use an alias like `../x`
/// or an absolute path to escape the install directory. Validating here
/// (the single point where aliases enter the scan) closes that for every
/// consumer, using the same [`is_valid_dependency_alias`] check the
/// resolver applies to direct dependencies.
fn dependencies_of(manifest: &Value) -> Vec<(String, String)> {
    ["dependencies", "devDependencies"]
        .into_iter()
        .filter_map(|field| manifest.get(field).and_then(Value::as_object))
        .flatten()
        .filter(|(alias, _)| is_valid_dependency_alias(alias))
        .map(|(alias, spec)| {
            (
                alias.clone(),
                spec.as_str()
                    .unwrap_or_default()
                    .to_string(),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;
