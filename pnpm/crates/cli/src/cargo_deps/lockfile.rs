use super::{
    CargoLockfilePolicy,
    CargoWorkspaceMetadata,
    WORKSPACE_INSTALL_CONCURRENCY,
    sparse_registry::fetch_sparse_index,
};
use crate::{
    cargo_deps::git::{
        GitPackage,
        GitSource,
    },
    process::Command,
};
use futures_util::{
    StreamExt,
    TryStreamExt,
    stream,
};
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
};
use path_packages::with_path_packages;
use pnpm_config::Config;
use pnpm_network::ThrottledClient;
use pnpm_pnpr_client::{
    CargoResolveOptions,
    PnprClient,
};
use pnpm_store_dir::StoreDir;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    fs,
    path::{
        Path,
        PathBuf,
    },
    str::FromStr,
    sync::Arc,
};

mod path_packages;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LockedCrate {
    pub(super) name: String,
    pub(super) version: String,
    pub(super) checksum: String,
}

/// What a `Cargo.lock` asks the install to provide, grouped by the kind of
/// source each package comes from. Workspace members carry no source and
/// are already on disk, so they appear in neither list.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct LockedPackages {
    pub(super) crates: Vec<LockedCrate>,
    pub(super) git: Vec<GitPackage>,
}

impl LockedPackages {
    pub(super) fn merge(self, other: Self) -> Result<Self> {
        Ok(Self {
            crates: merge_packages(
                "registry",
                self.crates.into_iter().chain(other.crates),
                LockedCrate::link_name,
            )?,
            git: merge_packages(
                "git",
                self.git.into_iter().chain(other.git),
                GitPackage::link_name,
            )?,
        })
    }

    /// The git sources the locked packages come from, deduplicated so the
    /// managed Cargo configuration declares each one once.
    pub(super) fn git_sources(&self) -> Vec<GitSource> {
        let mut sources: Vec<GitSource> = self.git
            .iter()
            .map(|package| GitSource::clone(&package.source))
            .collect();
        sources.sort();
        sources.dedup();
        sources
    }
}

fn merge_packages<Package: PartialEq>(
    kind: &str,
    packages: impl Iterator<Item = Package>,
    link_name: impl Fn(&Package) -> String,
) -> Result<Vec<Package>> {
    let mut merged = BTreeMap::new();
    for package in packages {
        let name = link_name(&package);
        match merged.entry(name) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(package);
            }
            std::collections::btree_map::Entry::Occupied(slot) if *slot.get() == package => {}
            std::collections::btree_map::Entry::Occupied(slot) => {
                let name = slot.key();
                return Err(miette::miette!(
                    "Cargo lockfiles contain conflicting {kind} package {name}",
                ));
            }
        }
    }
    Ok(merged.into_values().collect())
}

/// Canonical, as [`discover_workspace_roots`] returns them: a root is
/// compared against the checkout it belongs to, and Cargo may answer with a
/// path that still carries a symlink from the manifest it was asked about.
pub(crate) async fn workspace_root(
    manifest_path: &Path,
    checkout: Option<&Path>,
) -> Result<PathBuf> {
    let (_, metadata) = workspace_metadata(manifest_path, checkout).await?;
    canonical_cargo_path(&metadata.workspace_root)
}

pub(crate) async fn workspace_metadata(
    manifest_path: &Path,
    checkout: Option<&Path>,
) -> Result<(String, CargoWorkspaceMetadata)> {
    let document = read_cargo_metadata_for_manifest(manifest_path, checkout).await?;
    let metadata = serde_json::from_str::<CargoWorkspaceMetadata>(&document)
        .into_diagnostic()
        .wrap_err("read Cargo workspace root from metadata")?;
    Ok((document, metadata))
}

/// A Cargo workspace together with the `cargo metadata --no-deps` document
/// that discovered it, so what the install checks against the manifests does
/// not ask Cargo again.
pub(super) struct DiscoveredWorkspace {
    pub(super) root: PathBuf,
    pub(super) metadata: String,
}

pub(super) async fn discover_workspace_roots(
    manifests: &[PathBuf],
    checkout: Option<&Path>,
) -> Result<Vec<DiscoveredWorkspace>> {
    let mut pending = manifests
        .iter()
        .map(|manifest| canonical_cargo_path(manifest))
        .collect::<Result<BTreeSet<_>>>()?;
    let mut roots = BTreeMap::new();
    while !pending.is_empty() {
        let concurrency = if roots.is_empty() { 1 } else { WORKSPACE_INSTALL_CONCURRENCY };
        let batch =
            std::iter::from_fn(|| pending.pop_first()).take(concurrency).collect::<Vec<_>>();
        let metadata = stream::iter(batch)
            .map(|manifest| async move { workspace_metadata(&manifest, checkout).await })
            .buffer_unordered(concurrency)
            .try_collect::<Vec<_>>()
            .await?;
        for (document, workspace) in metadata {
            let root = canonical_cargo_path(&workspace.workspace_root)?;
            pending.remove(&root.join("Cargo.toml"));
            for package in workspace.packages {
                pending.remove(&canonical_cargo_path(&package.manifest_path)?);
            }
            roots.entry(root).or_insert(document);
        }
    }
    Ok(roots
        .into_iter()
        .map(|(root, metadata)| DiscoveredWorkspace { root, metadata })
        .collect())
}

/// Fail a frozen install when an existing `Cargo.lock` does not satisfy the
/// dependencies its workspace declares. An absent lockfile is left to
/// [`read_or_resolve_lockfile`].
pub(super) async fn verify_existing_lockfile(
    workspace: &DiscoveredWorkspace,
    checkout: Option<&Path>,
) -> Result<()> {
    let path = workspace.root.join("Cargo.lock");
    let lockfile = match fs::read_to_string(&path) {
        Ok(lockfile) => lockfile,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error)
                .into_diagnostic()
                .wrap_err_with(|| format!("read {}", path.display()));
        }
    };
    let cargo = super::toolchain::program("cargo", &workspace.root, checkout);
    let metadata = with_path_packages(&workspace.metadata, &cargo).await?;
    pnpm_cargo_resolver::verify_lockfile(&metadata, &lockfile)
        .wrap_err_with(|| {
            format!("{} is out of date, but --frozen-lockfile forbids updating it", path.display())
        })
}

pub(crate) fn canonical_cargo_path(path: &Path) -> Result<PathBuf> {
    dunce::canonicalize(path)
        .into_diagnostic()
        .wrap_err_with(|| format!("resolve Cargo workspace path {}", path.display()))
}

pub(super) async fn read_or_resolve_lockfile(
    config: &Config,
    root_dir: &Path,
    cargo_lock_path: &Path,
    checkout: Option<&Path>,
    frozen_lockfile: bool,
    lockfile_policy: CargoLockfilePolicy,
    http_client: &Arc<ThrottledClient>,
) -> Result<String> {
    if lockfile_policy == CargoLockfilePolicy::UseExisting {
        match fs::read_to_string(cargo_lock_path) {
            Ok(lockfile) => return Ok(lockfile),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .into_diagnostic()
                    .wrap_err_with(|| format!("read {}", cargo_lock_path.display()));
            }
        }
    }
    if frozen_lockfile {
        return Err(miette::miette!(
            "Cargo.lock is absent, but --frozen-lockfile forbids generating it"
        ));
    }
    let preferred_versions = read_cargo_lock_preferences(config, cargo_lock_path, lockfile_policy)?;
    let metadata = read_cargo_metadata(root_dir, checkout).await?;
    let source_overrides = super::resolution::has_source_overrides(root_dir)?;
    let git_dependencies = super::resolution::has_git_dependencies(&metadata)?;
    if source_overrides || git_dependencies {
        return super::resolution::resolve_with_cargo(config, root_dir, checkout, lockfile_policy)
            .await;
    }
    if let Some(lockfile) =
        resolve_via_pnpr_with_preferences(config, &metadata, &preferred_versions).await?
    {
        return Ok(lockfile);
    }
    let index_files =
        fetch_sparse_index(config, &metadata, &preferred_versions, http_client).await?;
    let source = pnpm_cargo_resolver::registry_source(config.cargo_index_url());
    let lockfile = pnpm_cargo_resolver::resolve_lockfile_with_preferences(
        &metadata,
        &index_files,
        &source,
        &preferred_versions,
    )
    .wrap_err("resolve Cargo dependencies")?;
    Ok(lockfile)
}

/// Resolve through the configured pnpr server, which walks the sparse
/// index server-side instead of making this client fetch one index file
/// per crate in the graph.
///
/// `None` when there is no server to ask, when the one configured
/// resolves npm alone, or when it refuses the request as one it cannot
/// handle: a server that does not serve this Cargo resolution means a
/// local resolve, not a failed install.
pub(super) async fn resolve_via_pnpr_with_preferences(
    config: &Config,
    metadata: &str,
    preferred_versions: &BTreeMap<String, Vec<String>>,
) -> Result<Option<String>> {
    let Some(pnpr_server) = config.pnpr_server.as_deref().filter(|_| !config.offline) else {
        return Ok(None);
    };
    let client = PnprClient::new(pnpr_server);
    if !pnpm_pnpr_client::server_resolves(&client, pnpr_server, pnpm_pnpr_client::CARGO_ECOSYSTEM)
        .await?
    {
        return Ok(None);
    }
    // Only the dependency graph leaves the machine: the rest of a
    // `cargo metadata` document describes local paths the server has no
    // use for.
    let metadata = pnpm_cargo_resolver::resolve_inputs(metadata)
        .wrap_err("reduce cargo metadata for the pnpr server")?;
    let resolved = client.resolve_cargo(CargoResolveOptions {
        metadata,
        preferred_versions: preferred_versions.clone(),
        registry: config.cargo_index_url().to_string(),
        authorization: config.auth_headers.for_secure_url(pnpr_server),
    })
    .await;
    match resolved {
        Err(error) if error.is_unsupported_request() => Ok(None),
        resolved => resolved
            .into_diagnostic()
            .wrap_err("resolve Cargo dependencies through the pnpr server")
            .map(Some),
    }
}

/// The registry versions `Cargo.lock` records, by crate name, for the
/// resolver to keep, from the registries the configured Cargo index serves.
/// Empty when `lockfile_policy` resolves afresh.
fn read_cargo_lock_preferences(
    config: &Config,
    path: &Path,
    lockfile_policy: CargoLockfilePolicy,
) -> Result<BTreeMap<String, Vec<String>>> {
    if lockfile_policy == CargoLockfilePolicy::Resolve {
        return Ok(BTreeMap::new());
    }
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => {
            return Err(error)
                .into_diagnostic()
                .wrap_err_with(|| format!("read {}", path.display()));
        }
    };
    let lockfile = cargo_lock::Lockfile::from_str(&contents)
        .into_diagnostic()
        .wrap_err_with(|| format!("parse {}", path.display()))?;
    let source = pnpm_cargo_resolver::registry_source(config.cargo_index_url());
    let mut preferences = BTreeMap::<String, Vec<String>>::new();
    for package in lockfile.packages {
        if package.source
            .as_ref()
            .is_some_and(|locked| {
                locked.is_registry()
                    && pnpm_cargo_resolver::serves_registry(&source, &locked.to_string())
            })
        {
            preferences
                .entry(package.name.as_str().to_string())
                .or_default()
                .push(package.version.to_string());
        }
    }
    Ok(preferences)
}

async fn read_cargo_metadata(root_dir: &Path, checkout: Option<&Path>) -> Result<String> {
    let document = read_cargo_metadata_for_manifest(&root_dir.join("Cargo.toml"), checkout).await?;
    let cargo = super::toolchain::program("cargo", root_dir, checkout);
    with_path_packages(&document, &cargo).await
}

async fn read_cargo_metadata_for_manifest(
    manifest_path: &Path,
    checkout: Option<&Path>,
) -> Result<String> {
    let cargo = super::toolchain::program(
        "cargo",
        manifest_path.parent().unwrap_or(manifest_path),
        checkout,
    );
    run_cargo_metadata(cargo, manifest_path).await
}

/// `cargo metadata --no-deps` for `manifest_path`, run with `cargo`.
async fn run_cargo_metadata(cargo: PathBuf, manifest_path: &Path) -> Result<String> {
    let manifest_path = manifest_path.to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(cargo)
            .args(["metadata", "--no-deps", "--format-version", "1", "--manifest-path"])
            .arg(&manifest_path)
            .output()
            .map(|output| (manifest_path, output))
    })
    .await
    .into_diagnostic()
    .wrap_err("join Cargo manifest discovery task")?
    .into_diagnostic()
    .wrap_err("run cargo metadata for manifest discovery")?;
    let (manifest_path, output) = output;
    if !output.status.success() {
        let manifest_path = manifest_path.display();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        return Err(miette::miette!("cargo metadata failed for {}: {}", manifest_path, stderr,));
    }
    String::from_utf8(output.stdout).into_diagnostic().wrap_err("decode cargo metadata output")
}

pub(super) fn parse_lockfile(input: &str, index_url: &str) -> Result<LockedPackages> {
    let lockfile =
        cargo_lock::Lockfile::from_str(input).into_diagnostic().wrap_err("parse Cargo.lock")?;
    let mut packages = LockedPackages::default();
    // One repository serves every package a checkout of it provides, so the
    // packages of a source share the description of it.
    let mut git_sources: BTreeMap<String, Arc<GitSource>> = BTreeMap::new();
    for package in lockfile.packages {
        let Some(source) = package.source.as_ref() else {
            continue;
        };
        if source.is_git() {
            let name = package.name.to_string();
            let version = package.version.to_string();
            validate_package_identity(&name, &version)?;
            let source = match git_sources.entry(source.to_string()) {
                std::collections::btree_map::Entry::Occupied(known) => Arc::clone(known.get()),
                std::collections::btree_map::Entry::Vacant(slot) => {
                    Arc::clone(slot.insert(Arc::new(GitSource::from_source_id(source)?)))
                }
            };
            packages.git.push(GitPackage { name, version, source });
            continue;
        }
        let crate_source = source.clone();
        packages.crates.push(locked_crate_from_package(package, &crate_source, index_url)?);
    }

    reject_duplicate_links("registry", packages.crates.iter().map(LockedCrate::link_name))?;
    reject_duplicate_links("git", packages.git.iter().map(GitPackage::link_name))?;
    Ok(packages)
}

/// Two packages that link into one Cargo directory source under the same
/// name are the same package to `cargo`, whichever of them it reads.
fn reject_duplicate_links(kind: &str, link_names: impl Iterator<Item = String>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for link_name in link_names {
        if !seen.insert(link_name.clone()) {
            return Err(miette::miette!(
                "Cargo.lock contains duplicate {kind} package {link_name}",
            ));
        }
    }
    Ok(())
}

fn locked_crate_from_package(
    package: cargo_lock::Package,
    source: &cargo_lock::SourceId,
    index_url: &str,
) -> Result<LockedCrate> {
    // A dependency that names no registry belongs to crates.io even when
    // the configured registry serves it, and one that names the configured
    // registry belongs to that. Both spellings of crates.io occur, the
    // canonical git identifier and the sparse index, and `cargo` writes
    // either.
    let expected_source = pnpm_cargo_resolver::registry_source(index_url);
    if !source.is_default_registry() && source.to_string() != expected_source {
        return Err(miette::miette!(
            "Cargo source {source:?} is neither crates.io nor the configured Cargo registry {expected_source:?}"
        ));
    }
    let name = package.name.to_string();
    let version = package.version.to_string();
    let checksum = package.checksum
        .ok_or_else(|| miette::miette!("registry package {name} {version} has no checksum"))?
        .to_string();
    validate_package_identity(&name, &version)?;
    if checksum.len() != 64 || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(miette::miette!("invalid checksum for crate {name} {version}"));
    }
    Ok(LockedCrate { name, version, checksum: checksum.to_ascii_lowercase() })
}

/// Both names reach the filesystem as the `<name>-<version>` directory a
/// Cargo source is linked under.
pub(super) fn validate_package_identity(name: &str, version: &str) -> Result<()> {
    validate_package_field("crate name", name, |byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
    })?;
    validate_package_field("crate version", version, |byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+')
    })
}

pub(super) fn validate_package_field(
    label: &str,
    value: &str,
    allowed: impl Fn(u8) -> bool,
) -> Result<()> {
    if value.is_empty() || !value.bytes().all(allowed) {
        return Err(miette::miette!("invalid {label} {value:?} in Cargo.lock"));
    }
    Ok(())
}

impl LockedCrate {
    pub(super) fn link_name(&self) -> String {
        format!("{}-{}", self.name, self.version)
    }

    /// The shared slot contains immutable crate source, not a dependency view.
    /// Unlike an npm GVS slot, it has no package-local dependency links, so its
    /// final identity component is the registry checksum rather than a graph
    /// hash. Cargo's workspace directory source supplies the graph-specific
    /// view, and Cargo writes compilation artifacts outside this slot.
    pub(super) fn store_slot(&self, store_dir: &StoreDir) -> PathBuf {
        store_dir
            .crates()
            .join(&self.name)
            .join(&self.version)
            .join(&self.checksum)
    }
}
