//! Building the executables of a crate, the way `cargo install --locked`
//! does, from sources in the store.
//!
//! The crate is unpacked into a build directory that is a Cargo workspace
//! like any other: its dependencies are installed with [`prepare`], and
//! `cargo build` compiles them offline. A build runs the build scripts and
//! procedural macros of the crate and of everything it depends on, so
//! asking for a crate's executables is asking for that code to run.

use super::{
    CargoLockfilePolicy,
    CreatedSlots,
    DownloadOptions,
    LockedCrate,
    PreparedInstall as _,
    cargo_auth_headers,
    download_crates,
    fetch_crate_index_file,
    prepare,
    registry_auth,
    toolchain::{
        self,
        ToolchainLink,
    },
};
use crate::{
    ecosystem_install::InstallContext,
    package_specifier::RegistryPackageSpecifier,
    process::Command,
};
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
};
use pnpm_config::Config;
use pnpm_network::ThrottledClient;
use pnpm_reporter::Reporter;
use serde::Deserialize;
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
    },
    fs,
    io::Read as _,
    path::{
        Path,
        PathBuf,
    },
    sync::{
        Arc,
        atomic::AtomicU8,
    },
};

/// The toolchain a crate's executables are built with.
const BUILD_TOOLCHAIN: &str = "[toolchain]\nchannel = \"stable\"\nprofile = \"minimal\"\n";

/// The directory, in the directory a crate is built into, that holds its
/// executables.
pub(crate) const BIN_DIR: &str = "bin";

/// One release of a crate in the configured Cargo index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CrateRelease {
    pub(crate) name: String,
    pub(crate) version: semver::Version,
    /// The checksum of the release's `.crate` archive.
    pub(crate) checksum: String,
}

/// The newest release of the crate `specifier` names that its version
/// requirement accepts.
pub(crate) async fn resolve_release(
    config: &Config,
    specifier: &RegistryPackageSpecifier,
    http_client: &ThrottledClient,
) -> Result<CrateRelease> {
    let name = &specifier.name;
    let requirement = specifier.version_spec
        .as_deref()
        .map(version_requirement)
        .transpose()
        .into_diagnostic()?;
    let auth_headers = cargo_auth_headers(config)?;
    let index_file = fetch_crate_index_file(config, &auth_headers, name, http_client).await?;
    let version =
        pnpm_cargo_resolver::latest_matching_version(name, &index_file, requirement.as_ref())?
            .ok_or_else(|| match &specifier.version_spec {
                Some(version_spec) => miette::miette!("crate {name} has no version {version_spec}"),
                None => miette::miette!("crate {name} has no version to install"),
            })?;
    let checksum = pnpm_cargo_resolver::version_checksum(name, &index_file, &version)?;
    Ok(CrateRelease { name: name.clone(), version, checksum })
}

/// A complete version names that release alone, as it does for `cargo
/// install`. Anything else is a requirement.
fn version_requirement(version_spec: &str) -> Result<semver::VersionReq, semver::Error> {
    match semver::Version::parse(version_spec) {
        Ok(version) => semver::VersionReq::parse(&format!("={version}")),
        Err(_) => semver::VersionReq::parse(version_spec),
    }
}

/// The `Cargo.lock` a build of a crate compiles against. Without one, the
/// build uses the crate's own `Cargo.lock`, as `cargo install --locked`
/// does, or resolves the crate's dependencies when it has none.
#[derive(Debug, Clone, Copy)]
pub(crate) enum BuildLock<'a> {
    Shipped,
    /// A `Cargo.lock` that lists the crates the build may compile, but not
    /// which of them depends on which. Cargo resolves the build offline
    /// from those crates alone.
    Pinned(&'a str),
}

/// Build `release` and put its executables into [`BIN_DIR`] of `out_dir`.
/// Returns their names, without the executable suffix.
///
/// A build is refused under `ignoreScripts`: it runs build scripts.
pub(crate) async fn build_executables<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    release: &CrateRelease,
    (out_dir, lock): (&Path, BuildLock<'_>),
) -> Result<Vec<String>> {
    if config.ignore_scripts {
        return Err(miette::miette!(
            "Building crate {} runs build scripts, which ignoreScripts forbids",
            release.name,
        ));
    }
    let build_dir = out_dir.join("build");
    let built = build_in::<Reporter>(
        config,
        http_client,
        release,
        (&build_dir, lock),
        &out_dir.join(BIN_DIR),
    )
    .await;
    // The target directory of a build is far larger than what it produces.
    let _ = fs::remove_dir_all(&build_dir);
    built
}

async fn build_in<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    release: &CrateRelease,
    (build_dir, lock): (&Path, BuildLock<'_>),
    bin_dir: &Path,
) -> Result<Vec<String>> {
    unpack_sources::<Reporter>(config, Arc::clone(&http_client), release, build_dir).await?;
    let build_dir = dunce::canonicalize(build_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("resolve {}", build_dir.display()))?;
    if let BuildLock::Pinned(cargo_lock) = lock {
        let path = build_dir.join("Cargo.lock");
        fs::write(&path, cargo_lock)
            .into_diagnostic()
            .wrap_err_with(|| format!("write {}", path.display()))?;
    }
    let manifest = build_dir.join("Cargo.toml");
    install_dependencies::<Reporter>(config, http_client, &build_dir, &manifest).await?;
    let cargo = toolchain::program("cargo", &build_dir, Some(&build_dir));
    let crate_name = release.name.clone();
    let locked = matches!(lock, BuildLock::Shipped);
    let executables = tokio::task::spawn_blocking(move || {
        let artifacts = compile(&cargo, (&build_dir, locked), &crate_name)?;
        Ok::<_, miette::Report>(built_executables(&artifacts, &manifest))
    })
    .await
    .into_diagnostic()
    .wrap_err("join the crate build")??;
    if executables.is_empty() {
        return Err(miette::miette!("crate {} has no executables", release.name));
    }
    collect_executables(&executables, bin_dir)
}

/// What a build of a crate compiles, which [`resolve_build`] settles.
pub(crate) struct ResolvedBuild {
    /// The `Cargo.lock` of the build.
    pub(crate) cargo_lock: String,
    /// The executables `cargo build --bins` builds with the crate's default
    /// features, without the executable suffix.
    pub(crate) bins: Vec<String>,
}

/// Settle what [`build_executables`] would compile for `release` with
/// [`BuildLock::Shipped`], without building it. Works in `work_dir`, which
/// is removed afterwards.
pub(crate) async fn resolve_build<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    release: &CrateRelease,
    work_dir: &Path,
) -> Result<ResolvedBuild> {
    let resolved = resolve_build_in::<Reporter>(config, http_client, release, work_dir).await;
    let _ = fs::remove_dir_all(work_dir);
    resolved
}

async fn resolve_build_in<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    release: &CrateRelease,
    work_dir: &Path,
) -> Result<ResolvedBuild> {
    let build_dir = work_dir.join("build");
    unpack_sources::<Reporter>(config, Arc::clone(&http_client), release, &build_dir).await?;
    let build_dir = dunce::canonicalize(&build_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("resolve {}", build_dir.display()))?;
    let manifest = build_dir.join("Cargo.toml");
    provision_toolchain::<Reporter>(config, &http_client, &build_dir, &manifest).await?;
    let context =
        InstallContext { config, http_client, lockfile_only: true, frozen_lockfile: false };
    let prepared = prepare::<Reporter>(
        context,
        vec![build_dir.clone()],
        Some(build_dir.clone()),
        CargoLockfilePolicy::UseExisting,
    )
    .await?;
    let cargo_lock = prepared
        .into_iter()
        .next()
        .expect("one workspace was prepared")
        .lock;
    let metadata =
        super::lockfile::read_cargo_metadata_for_manifest(&manifest, Some(&build_dir)).await?;
    let bins = default_bins(&metadata, &release.name)?;
    if bins.is_empty() {
        return Err(miette::miette!("crate {} has no executables", release.name));
    }
    Ok(ResolvedBuild { cargo_lock, bins })
}

/// What `cargo metadata` reports about a package.
#[derive(Deserialize)]
struct MetadataDocument {
    packages: Vec<MetadataPackage>,
}

#[derive(Deserialize)]
struct MetadataPackage {
    name: String,
    targets: Vec<MetadataTarget>,
    #[serde(default)]
    features: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct MetadataTarget {
    name: String,
    kind: Vec<String>,
    #[serde(default, rename = "required-features")]
    required_features: Vec<String>,
}

/// The executables of the crate `crate_name` in `metadata`, the output of
/// `cargo metadata`, that its default features build.
fn default_bins(metadata: &str, crate_name: &str) -> Result<Vec<String>> {
    let document: MetadataDocument = serde_json::from_str(metadata)
        .into_diagnostic()
        .wrap_err("parse the output of cargo metadata")?;
    let package = document.packages
        .into_iter()
        .find(|package| package.name == crate_name)
        .ok_or_else(|| miette::miette!("cargo metadata does not list crate {crate_name}"))?;
    let enabled = default_features(&package.features);
    let mut bins: Vec<String> = package.targets
        .into_iter()
        .filter(|target| {
            target.kind
                .iter()
                .any(|kind| kind == "bin")
        })
        .filter(|target| {
            target.required_features
                .iter()
                .all(|feature| enabled.contains(feature.as_str()))
        })
        .map(|target| target.name)
        .collect();
    bins.sort();
    Ok(bins)
}

/// The features `default` enables, directly or through other features.
fn default_features(features: &BTreeMap<String, Vec<String>>) -> BTreeSet<&str> {
    let mut enabled = BTreeSet::new();
    let mut pending = vec!["default"];
    while let Some(feature) = pending.pop() {
        let Some(enables) = features.get(feature) else { continue };
        for enabled_feature in enables {
            // `dep:<name>` and `<dependency>/<feature>` enable no feature of
            // the crate itself.
            if enabled_feature.contains([':', '/']) {
                continue;
            }
            if enabled.insert(enabled_feature.as_str()) {
                pending.push(enabled_feature);
            }
        }
    }
    enabled
}

/// Install the toolchain the build directory names and the dependencies of
/// the crate in it, as an install of a Cargo workspace does.
async fn install_dependencies<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    build_dir: &Path,
    manifest: &Path,
) -> Result<()> {
    provision_toolchain::<Reporter>(config, &http_client, build_dir, manifest).await?;
    let context =
        InstallContext { config, http_client, lockfile_only: false, frozen_lockfile: false };
    let prepared = prepare::<Reporter>(
        context,
        vec![build_dir.to_path_buf()],
        Some(build_dir.to_path_buf()),
        CargoLockfilePolicy::UseExisting,
    )
    .await?;
    for mut workspace in prepared {
        workspace.publish()?;
    }
    Ok(())
}

async fn provision_toolchain<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: &Arc<ThrottledClient>,
    build_dir: &Path,
    manifest: &Path,
) -> Result<()> {
    toolchain::provision_for_command::<Reporter>(
        config,
        http_client,
        &[manifest.to_path_buf()],
        Some(build_dir),
        ToolchainLink::Preserve,
    )
    .await
}

/// Unpack the sources of `release` into `build_dir`, with the toolchain
/// file that names [`BUILD_TOOLCHAIN`].
async fn unpack_sources<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    release: &CrateRelease,
    build_dir: &Path,
) -> Result<()> {
    let store_dir = &config.store_dir;
    store_dir
        .init()
        .into_diagnostic()
        .wrap_err_with(|| format!("initialize cargo package store at {}", store_dir.display()))?;
    let _store_lock =
        config.lock_store_for_use().wrap_err("lock the store while unpacking a crate")?;
    let crate_name = &release.name;
    let slots = download_crates::<Reporter>(DownloadOptions {
        config,
        packages: vec![LockedCrate {
            name: crate_name.clone(),
            version: release.version.to_string(),
            checksum: release.checksum.clone(),
        }],
        http_client,
        logged_methods: Arc::new(AtomicU8::new(0)),
        requester: build_dir.display().to_string(),
        // No workspace that outlives the build links the slot.
        created_slots: CreatedSlots::Record,
    })
    .await?;
    let (_, slot) = slots.first().expect("one crate was asked for");
    let unpack = || {
        fs::create_dir_all(build_dir)?;
        pnpm_fs::copy_dir_contents(slot, build_dir)?;
        // The crate's own Cargo configuration and toolchain choice are for
        // its repository. `cargo install` reads neither.
        for shipped in [".cargo", pnpm_deps_restorer::CARGO_CHECKSUM_FILE, "rust-toolchain"] {
            remove_shipped(&build_dir.join(shipped))?;
        }
        fs::write(build_dir.join("rust-toolchain.toml"), BUILD_TOOLCHAIN)
    };
    unpack()
        .into_diagnostic()
        .wrap_err_with(|| format!("unpack crate {crate_name} into {}", build_dir.display()))
}

fn remove_shipped(path: &Path) -> std::io::Result<()> {
    let removed = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
    match removed {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// What Cargo reports having built, as one line of its JSON messages.
#[derive(Deserialize)]
struct Artifact {
    reason: String,
    manifest_path: PathBuf,
    target: ArtifactTarget,
    executable: Option<PathBuf>,
}

#[derive(Deserialize)]
struct ArtifactTarget {
    kind: Vec<String>,
}

/// The executables of the package at `manifest` among `messages`, the JSON
/// messages of a build. Cargo names where it put each one, which depends
/// on the user's configuration, such as `build.target`.
fn built_executables(messages: &str, manifest: &Path) -> Vec<PathBuf> {
    messages
        .lines()
        .map(serde_json::from_str::<Artifact>)
        .filter_map(Result::ok)
        .filter(|artifact| artifact.reason == "compiler-artifact")
        .filter(|artifact| artifact.manifest_path == manifest)
        .filter(|artifact| {
            artifact.target.kind
                .iter()
                .any(|kind| kind == "bin")
        })
        .filter_map(|artifact| artifact.executable)
        .collect()
}

/// Compile the executables of the crate in `build_dir`, and return
/// Cargo's JSON messages. Cargo reports its progress and its diagnostics
/// on stderr, which is passed through.
///
/// Cargo's home is the build directory for the build. `cargo install`
/// builds a crate from sources inside Cargo's home, and a build script may
/// tell a registry build from a checkout by that, as the one of `dylint`
/// does. The configuration in the user's Cargo home, which names such
/// things as the linker, is passed on by path.
///
/// Without `locked`, Cargo completes the `Cargo.lock` in the build
/// directory from the vendored crates.
fn compile(cargo: &Path, (build_dir, locked): (&Path, bool), crate_name: &str) -> Result<String> {
    let mut command = Command::new(cargo);
    command.args(["build", "--release", "--offline", "--bins"]);
    if locked {
        command.arg("--locked");
    }
    command.arg("--message-format=json-render-diagnostics");
    command
        .arg("--target-dir")
        .arg(build_dir.join("target"));
    if let Some(user_config) = user_cargo_config() {
        command.arg("--config").arg(user_config);
    }
    command
        .env("CARGO_HOME", build_dir)
        .current_dir(build_dir)
        .stdin(crate::process::Stdio::null())
        .stdout(crate::process::Stdio::piped())
        .stderr(crate::process::Stdio::inherit());
    // A toolchain pnpm installed is run by path, so its `cargo` is told
    // which `rustc` is its own.
    if let Some(bin_dir) = cargo.parent().filter(|_| cargo.is_absolute()) {
        command
            .env("RUSTC", bin_dir.join(format!("rustc{}", std::env::consts::EXE_SUFFIX)))
            .env_remove("RUSTUP_TOOLCHAIN");
    }
    let mut run = || {
        // The build ends with pnpm, as a command `dlx` runs does.
        let mut child = pnpm_executor::spawn_child(&mut command, None)?;
        let mut messages = Vec::new();
        if let Some(mut stdout) = child.child_mut().stdout.take() {
            stdout.read_to_end(&mut messages)?;
        }
        Ok::<_, std::io::Error>((child.wait()?, messages))
    };
    let (status, messages) = run().into_diagnostic().wrap_err("run cargo build")?;
    if !status.success() {
        return Err(miette::miette!("cargo build failed for crate {crate_name} ({status})"));
    }
    Ok(String::from_utf8_lossy(&messages).into_owned())
}

/// The configuration file in the user's Cargo home, if there is one: the
/// one Cargo reads where both names exist. The path is absolute, since
/// Cargo runs in the build directory.
fn user_cargo_config() -> Option<PathBuf> {
    let cargo_home = registry_auth::cargo_home::<pnpm_config::Host>()?;
    let cargo_home = std::path::absolute(cargo_home).ok()?;
    ["config", "config.toml"]
        .map(|name| cargo_home.join(name))
        .into_iter()
        .find(|config| config.is_file())
}

/// Move `executables` into `bin_dir`. Returns their names, without the
/// executable suffix.
fn collect_executables(executables: &[PathBuf], bin_dir: &Path) -> Result<Vec<String>> {
    fs::create_dir_all(bin_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("create {}", bin_dir.display()))?;
    let mut names = Vec::new();
    for executable in executables {
        let file_name = executable.file_name().expect("an executable has a file name");
        fs::rename(executable, bin_dir.join(file_name))
            .into_diagnostic()
            .wrap_err_with(|| {
                format!("move {} into {}", executable.display(), bin_dir.display())
            })?;
        names.extend(
            executable
                .file_stem()
                .and_then(|name| name.to_str())
                .map(str::to_string),
        );
    }
    Ok(names)
}

#[cfg(test)]
mod tests;
