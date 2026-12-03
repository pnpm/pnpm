//! Server-side dependency resolution backed by pacquet.
//!
//! Writes a throwaway project, resolves it lockfile-only (so
//! `node_modules` is never linked and no tarball is fetched), then reads
//! the produced lockfile back. pnpr serves no files, so the store is
//! never populated with package contents, the client fetches every
//! tarball itself.

use std::{
    collections::HashSet,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

use dashmap::DashMap;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    LockfileSettingsCheck,
    PnpmfileChecksumCheck,
    check_lockfile_settings,
    satisfies_package_manifest,
};
use pnpm_network::{
    AuthHeaders,
    ThrottledClient,
};
use pnpm_package_manager::{
    Install,
    ResolutionObserver,
    ResolvedPackages,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::SilentReporter;
use tokio::io::AsyncWriteExt;

use super::protocol::{
    ProjectDeps,
    ResolveRequest,
};

use install::ResolutionInstall;

mod install;

#[derive(Debug)]
pub enum ResolveError {
    Io(std::io::Error),
    Manifest(String),
    Install { message: String, code: Option<String> },
    NoLockfile,
}

pub struct ResolveResult {
    pub lockfile: Lockfile,
    pub allowed_picks: Vec<String>,
}

impl ResolveError {
    pub fn install(message: impl Into<String>) -> Self {
        Self::Install { message: message.into(), code: None }
    }
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolveError::Io(err) => write!(f, "{err}"),
            ResolveError::Manifest(msg) => write!(f, "failed to read manifest: {msg}"),
            ResolveError::Install { message, .. } => write!(f, "resolution failed: {message}"),
            ResolveError::NoLockfile => write!(f, "resolution produced no lockfile"),
        }
    }
}

impl From<std::io::Error> for ResolveError {
    fn from(err: std::io::Error) -> Self {
        ResolveError::Io(err)
    }
}

/// What writing a request's importers left in the temp workspace.
struct Workspace<'a> {
    /// The importer dirs below the root, in request order.
    member_dirs: Vec<&'a str>,
    /// Whether one of the importers was the root itself.
    wrote_root: bool,
}

/// Resolve a request lockfile-only and return the produced lockfile.
/// The store is intentionally left untouched (no tarball is fetched):
/// tarball downloads happen later from upstream URLs or an upstream's
/// `/~<name>/` registry endpoint.
///
/// A request is reconstructed as a real workspace in the temp dir (a
/// `package.json` per requested project and, when there are members, a
/// `pnpm-workspace.yaml` listing their dirs) so pacquet's install path
/// discovers and resolves every importer in one pass, producing a lockfile
/// keyed by the same POSIX importer dirs the client sent.
fn resolve_install_config<'a>(
    config: &'a Config,
    input_lockfile: Option<&Lockfile>,
) -> std::borrow::Cow<'a, Config> {
    if input_lockfile.is_some_and(Lockfile::is_next_format) {
        let mut v13_config = config.clone();
        v13_config.lockfile_format = pnpm_lockfile::LockfileFormat::V13;
        std::borrow::Cow::Owned(v13_config)
    } else {
        std::borrow::Cow::Borrowed(config)
    }
}

pub async fn resolve(
    config: &Config,
    client: &Arc<ThrottledClient>,
    request: &ResolveRequest,
    auth_headers: &Arc<AuthHeaders>,
    observer: Option<Arc<dyn ResolutionObserver>>,
) -> Result<ResolveResult, ResolveError> {
    let temp = tempfile::Builder::new().prefix("pnpr-resolve-").tempdir()?;
    let dir = temp.path();

    let manifest = prepare_resolve_workspace(dir, request).await?;
    let lockfile_path = write_input_lockfile(dir, request.lockfile.as_ref())?;

    let resolved_packages: ResolvedPackages = DashMap::new();
    let install_config = resolve_install_config(config, request.lockfile.as_ref());
    ResolutionInstall { config: install_config.as_ref(), client, request, auth_headers, observer }
        .build(&resolved_packages, &manifest, &lockfile_path)
        .run_with_prompt_eligibility::<SilentReporter>(false)
        .await
        .map_err(|err| {
            let code = miette::Diagnostic::code(&err).map(|code| code.to_string());
            ResolveError::Install { message: err.to_string(), code }
        })?;

    let resolved_excludes = pnpm_config::WorkspaceSettings::load_at(dir)
        .map_err(|err| err.to_string())
        .map_err(ResolveError::install)?
        .and_then(|settings| settings.minimum_release_age_exclude)
        .unwrap_or_default();
    let allowed_picks =
        newly_allowed_picks(request.minimum_release_age_exclude.as_deref(), &resolved_excludes)?;
    let lockfile = Lockfile::load_wanted_from_dir(dir)
        .map_err(|err| err.to_string())
        .map_err(ResolveError::install)?
        .ok_or(ResolveError::NoLockfile)?;
    Ok(ResolveResult { lockfile, allowed_picks })
}

fn newly_allowed_picks(
    requested: Option<&[String]>,
    resolved: &[String],
) -> Result<Vec<String>, ResolveError> {
    let requested = pnpm_config::version_policy::expand_package_version_exclusions(
        requested.unwrap_or_default(),
    )
    .map_err(|err| err.to_string())
    .map_err(ResolveError::install)?;
    let resolved = pnpm_config::version_policy::expand_package_version_exclusions(resolved)
        .map_err(|err| err.to_string())
        .map_err(ResolveError::install)?;
    let mut added: Vec<_> = resolved
        .difference(&requested)
        .cloned()
        .collect();
    added.sort();
    pnpm_config::version_policy::merge_package_version_specs(added)
        .map_err(|err| err.to_string())
        .map_err(ResolveError::install)
}

async fn prepare_resolve_workspace(
    dir: &Path,
    request: &ResolveRequest,
) -> Result<PackageManifest, ResolveError> {
    let projects = request.projects_normalized();
    let Workspace { member_dirs, wrote_root } = write_importer_manifests(dir, &projects).await?;
    write_workspace_manifest(dir, &member_dirs).await?;
    root_manifest(dir, wrote_root)
}

fn write_input_lockfile(
    dir: &Path,
    input_lockfile: Option<&Lockfile>,
) -> Result<PathBuf, ResolveError> {
    let lockfile_path = dir.join(Lockfile::FILE_NAME);
    if let Some(lockfile) = input_lockfile {
        lockfile
            .save_to_path(&lockfile_path, pnpm_lockfile::SymlinkedLockfile::Refuse)
            .map_err(|err| err.to_string())
            .map_err(ResolveError::install)?;
    }
    Ok(lockfile_path)
}

/// Install needs an active manifest, but keeping this stand-in in
/// memory prevents workspace discovery from inventing a `.` importer
/// that the client did not request.
fn root_manifest(dir: &Path, wrote_root: bool) -> Result<PackageManifest, ResolveError> {
    let manifest_path = dir.join("package.json");
    if wrote_root {
        return PackageManifest::from_path(manifest_path)
            .map_err(|err| err.to_string())
            .map_err(ResolveError::Manifest);
    }
    Ok(PackageManifest::from_value(
        manifest_path,
        serde_json::json!({ "name": "pnpr-resolve", "version": "0.0.0" }),
    ))
}

/// Declare the workspace, but only when there are members: a lone root
/// importer resolves as a plain single project (no workspace file).
async fn write_workspace_manifest(dir: &Path, member_dirs: &[&str]) -> Result<(), ResolveError> {
    if member_dirs.is_empty() {
        return Ok(());
    }
    let mut yaml = String::from("packages:\n");
    for member in member_dirs {
        // Emit each dir as a double-quoted scalar (JSON strings are valid
        // YAML) so a dir with YAML-significant characters (`:`, `#`, leading
        // `-`, ...) stays a plain string instead of being reparsed as a
        // mapping or breaking the document.
        let quoted = serde_json::to_string(member)
            .map_err(|err| err.to_string())
            .map_err(ResolveError::install)?;
        yaml.push_str("  - ");
        yaml.push_str(&quoted);
        yaml.push('\n');
    }
    tokio::fs::write(dir.join("pnpm-workspace.yaml"), yaml).await?;
    Ok(())
}

/// Write one `package.json` per importer into the temp workspace.
async fn write_importer_manifests<'a>(
    dir: &Path,
    projects: &'a [ProjectDeps],
) -> Result<Workspace<'a>, ResolveError> {
    let mut member_dirs: Vec<&str> = Vec::new();
    let mut seen_dirs: HashSet<&str> = HashSet::new();
    let mut wrote_root = false;
    for project in projects {
        let rel = sanitized_importer_dir(&project.dir)?;
        // Reject duplicate importer dirs (including several that normalize
        // to `.`): writing the same `package.json` twice would silently
        // drop the earlier project's dependency map.
        if !seen_dirs.insert(rel) {
            return Err(ResolveError::install(format!("duplicate importer dir: {rel:?}")));
        }
        let project_dir = if rel == "." {
            wrote_root = true;
            dir.to_path_buf()
        } else {
            member_dirs.push(rel);
            dir.join(rel)
        };
        tokio::fs::create_dir_all(&project_dir).await?;
        write_importer_manifest(&project_dir, rel, project).await?;
    }
    Ok(Workspace { member_dirs, wrote_root })
}

/// Write one importer's manifest, exclusively.
///
/// The temp dir starts empty and the caller already rejected byte-equal dirs,
/// so an existing `package.json` means two importer dirs addressed the same
/// directory, `packages/Foo` and `packages/foo` on a case-insensitive
/// filesystem. Creating the file exclusively lets the host's own path
/// semantics catch that, which a string comparison here cannot do portably.
async fn write_importer_manifest(
    project_dir: &Path,
    rel: &str,
    project: &ProjectDeps,
) -> Result<(), ResolveError> {
    let manifest_json = importer_manifest_json(project, rel);
    let manifest_bytes = serde_json::to_vec(&manifest_json)
        .map_err(|err| err.to_string())
        .map_err(ResolveError::install)?;
    let opened = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(project_dir.join("package.json"))
        .await;
    let mut file = match opened {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(ResolveError::install(format!(
                "duplicate importer dir: {rel:?} resolves to a directory already written by another importer",
            )));
        }
        Err(err) => return Err(err.into()),
    };
    file.write_all(&manifest_bytes).await?;
    // `tokio::fs::File` buffers and does not flush on drop, so the manifest has
    // to be flushed before it is read back.
    file.flush().await?;
    Ok(())
}

/// The manifest the server resolves the importer at `rel` from.
fn importer_manifest_json(project: &ProjectDeps, rel: &str) -> serde_json::Value {
    let mut manifest = serde_json::json!({
        "name": project.name.clone().unwrap_or_else(|| importer_manifest_name(rel)),
        "version": project.version.as_deref().unwrap_or("0.0.0"),
        "publishConfig": project.publish_config,
        "dependencies": project.dependencies,
        "devDependencies": project.dev_dependencies,
        "optionalDependencies": project.optional_dependencies,
        "peerDependencies": project.peer_dependencies,
    });
    if let Some(dependencies_meta) = &project.dependencies_meta {
        manifest["dependenciesMeta"] = serde_json::Value::Object(dependencies_meta.clone());
    }
    manifest
}

/// Return the caller's frozen input lockfile when pacquet's freshness
/// checks prove the server's lockfile-only resolve would return it
/// unchanged.
pub fn fresh_frozen_input_lockfile(config: &Config, request: &ResolveRequest) -> Option<Lockfile> {
    if request.update_patches
        || request.update_checksums
        || request.fix_lockfile
        || !request.frozen_lockfile
        || !request.prefer_frozen_lockfile.unwrap_or(true)
    {
        return None;
    }
    if request_has_overrides(request) || config_transforms_lockfile(config) {
        return None;
    }

    let lockfile = request.lockfile.as_ref()?;
    check_frozen_settings(config, request, lockfile)?;

    if request.ignore_manifest_check {
        return Some(lockfile.clone());
    }

    let mut projects = request.projects_normalized();
    if projects.len() != 1 {
        return None;
    }
    let project = projects.pop()?;
    // `.` is the only root importer `sanitized_importer_dir` accepts, so
    // this fast path must not recognize any other spelling of it.
    if project.dir != "." {
        return None;
    }
    let importer = lockfile.importers.get(Lockfile::ROOT_IMPORTER_KEY)?;
    let temp = tempfile::Builder::new()
        .prefix("pnpr-frozen-")
        .tempdir()
        .ok()?;
    let manifest_path = temp.path().join("package.json");
    let manifest_json = importer_manifest_json(&project, &project.dir);
    std::fs::write(&manifest_path, serde_json::to_vec(&manifest_json).ok()?).ok()?;
    let manifest = PackageManifest::from_path(manifest_path).ok()?;
    satisfies_package_manifest(importer, &manifest, config.auto_install_peers, &|_: &str| false)
        .ok()?;

    Some(lockfile.clone())
}

fn request_has_overrides(request: &ResolveRequest) -> bool {
    request.overrides
        .as_ref()
        .is_some_and(|value| match value {
            serde_json::Value::Object(map) => !map.is_empty(),
            serde_json::Value::Null => false,
            _ => true,
        })
}

/// Whether the config rewrites the dependency graph in a way a lockfile
/// cannot be checked against without a resolve.
fn config_transforms_lockfile(config: &Config) -> bool {
    config.package_extensions
        .as_ref()
        .is_some_and(|extensions| !extensions.is_empty())
        || config.ignored_optional_dependencies
            .as_ref()
            .is_some_and(|patterns| !patterns.is_empty())
        || config.patched_dependencies
            .as_ref()
            .is_some_and(|map| !map.is_empty())
        || config.patched_dependency_hashes_override
            .as_ref()
            .is_some_and(|map| !map.is_empty())
        || config.inject_workspace_packages
}

/// Validate a client-supplied importer dir before joining it onto the
/// server's temp dir. The client normalizes to POSIX relative paths, so
/// anything absolute, backslash- or colon-bearing, or containing a
/// non-canonical component is rejected rather than risking a write outside
/// the temp workspace or allowing two importer IDs to address the same path.
/// The exact `.` value is the only accepted root importer.
fn sanitized_importer_dir(dir: &str) -> Result<&str, ResolveError> {
    if dir == "." {
        return Ok(".");
    }
    if dir.is_empty()
        || dir.starts_with('/')
        || dir.contains('\\')
        || dir.contains(':')
        || dir
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return Err(ResolveError::install(format!("unsafe importer dir: {dir:?}")));
    }
    Ok(dir)
}

/// A synthetic, unique `name` for an importer's throwaway manifest. The
/// importer is keyed in the lockfile by its dir, not its name, so the
/// name only needs to be present and distinct across members.
///
/// The dir → name mapping is injective: `-` is first escaped to `--`,
/// then `/` becomes `-`, so distinct dirs (e.g. `packages/foo` vs
/// `packages-foo`) never collide on the same manifest name.
fn importer_manifest_name(dir: &str) -> String {
    if dir == "." {
        "pnpr-resolve".to_string()
    } else {
        format!("pnpr-importer-{}", dir.replace('-', "--").replace('/', "-"))
    }
}

#[cfg(test)]
mod tests;

/// Compare against the client's effective catalogs. Its pnpmfile already ran
/// client-side, so there is no server-side checksum to compare.
fn check_frozen_settings(
    config: &Config,
    request: &ResolveRequest,
    lockfile: &Lockfile,
) -> Option<()> {
    let no_catalogs = Catalogs::new();
    let resolution_settings = lockfile
        .is_next_format()
        .then(|| {
            let mut v13_config = config.clone();
            v13_config.lockfile_format = pnpm_lockfile::LockfileFormat::V13;
            pnpm_package_manager::resolution_settings_from_config(&v13_config)
        });
    check_lockfile_settings(
        lockfile,
        LockfileSettingsCheck {
            // The client validated `lockfile.integrityTarget` against the
            // lockfile before sending a frozen request.
            integrity_target: lockfile.integrity_target(),
            catalogs: request.catalogs.as_ref().unwrap_or(&no_catalogs),
            overrides: None,
            package_extensions_checksum: None,
            ignored_optional_dependencies: None,
            patched_dependencies: None,
            resolution: pnpm_lockfile::ResolutionSettingsCheck {
                auto_install_peers: config.auto_install_peers,
                dedupe_peers: config.dedupe_peers,
                exclude_links_from_lockfile: config.exclude_links_from_lockfile,
                add_missing_peer_types: config.add_missing_peer_types,
                inject_workspace_packages: config.inject_workspace_packages,
                peers_suffix_max_length: config.peers_suffix_max_length,
                pnpmfile_checksum: PnpmfileChecksumCheck::Skip,
                resolution_settings: resolution_settings.as_ref(),
            },
        },
    )
    .ok()?;

    Some(())
}
