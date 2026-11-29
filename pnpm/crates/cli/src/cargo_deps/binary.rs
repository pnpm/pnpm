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
    workspace_metadata,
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
    fs,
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

/// Build `release` and put its executables into [`BIN_DIR`] of `out_dir`.
/// Returns their names, without the executable suffix.
pub(crate) async fn build_executables<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    release: &CrateRelease,
    out_dir: &Path,
) -> Result<Vec<String>> {
    let build_dir = out_dir.join("build");
    let built =
        build_in::<Reporter>(config, http_client, release, &build_dir, &out_dir.join(BIN_DIR))
            .await;
    // The target directory of a build is far larger than what it produces.
    let _ = fs::remove_dir_all(&build_dir);
    built
}

async fn build_in<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    release: &CrateRelease,
    build_dir: &Path,
    bin_dir: &Path,
) -> Result<Vec<String>> {
    unpack_sources::<Reporter>(config, Arc::clone(&http_client), release, build_dir).await?;
    let build_dir = dunce::canonicalize(build_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("resolve {}", build_dir.display()))?;
    let manifest = build_dir.join("Cargo.toml");
    install_dependencies::<Reporter>(config, http_client, &build_dir, &manifest).await?;
    let (metadata, _) = workspace_metadata(&manifest, Some(&build_dir)).await?;
    let names = executable_names(&metadata, &manifest)?;
    if names.is_empty() {
        return Err(miette::miette!("crate {} has no executables", release.name));
    }
    let cargo = toolchain::program("cargo", &build_dir, Some(&build_dir));
    let target_dir = build_dir.join("target");
    let crate_name = release.name.clone();
    tokio::task::spawn_blocking({
        let build_dir = build_dir.clone();
        let target_dir = target_dir.clone();
        move || compile(&cargo, &build_dir, &target_dir, &crate_name)
    })
    .await
    .into_diagnostic()
    .wrap_err("join the crate build")??;
    collect_executables(&target_dir.join("release"), bin_dir, names)
}

/// Install the toolchain the build directory names and the dependencies of
/// the crate in it, as an install of a Cargo workspace does.
async fn install_dependencies<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    build_dir: &Path,
    manifest: &Path,
) -> Result<()> {
    toolchain::provision_for_command::<Reporter>(
        config,
        &http_client,
        &[manifest.to_path_buf()],
        Some(build_dir),
        ToolchainLink::Preserve,
    )
    .await?;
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

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<MetadataPackage>,
}

#[derive(Deserialize)]
struct MetadataPackage {
    manifest_path: PathBuf,
    targets: Vec<MetadataTarget>,
}

#[derive(Deserialize)]
struct MetadataTarget {
    name: String,
    kind: Vec<String>,
}

/// The executables the package at `manifest` declares, read from the
/// `cargo metadata` document `metadata`.
fn executable_names(metadata: &str, manifest: &Path) -> Result<Vec<String>> {
    let metadata: Metadata = serde_json::from_str(metadata)
        .into_diagnostic()
        .wrap_err("read the targets of the crate from cargo metadata")?;
    Ok(metadata.packages
        .into_iter()
        .filter(|package| package.manifest_path == manifest)
        .flat_map(|package| package.targets)
        .filter(|target| {
            target.kind
                .iter()
                .any(|kind| kind == "bin")
        })
        .map(|target| target.name)
        .collect())
}

/// Compile the executables of the crate in `build_dir`. Cargo reports its
/// progress on stderr, which is passed through.
///
/// Cargo's home is the build directory for the build. `cargo install`
/// builds a crate from sources inside Cargo's home, and a build script may
/// tell a registry build from a checkout by that, as the one of `dylint`
/// does. The configuration in the user's Cargo home, which names such
/// things as the linker, is passed on by path.
fn compile(cargo: &Path, build_dir: &Path, target_dir: &Path, crate_name: &str) -> Result<()> {
    let mut command = Command::new(cargo);
    command.args(["build", "--release", "--locked", "--offline", "--bins", "--target-dir"]);
    command.arg(target_dir);
    if let Some(user_config) = user_cargo_config() {
        command.arg("--config").arg(user_config);
    }
    command
        .env("CARGO_HOME", build_dir)
        .current_dir(build_dir)
        .stdin(crate::process::Stdio::null())
        .stdout(crate::process::Stdio::null());
    // A toolchain pnpm installed is run by path, so its `cargo` is told
    // which `rustc` is its own.
    if let Some(bin_dir) = cargo.parent().filter(|_| cargo.is_absolute()) {
        command
            .env("RUSTC", bin_dir.join(format!("rustc{}", std::env::consts::EXE_SUFFIX)))
            .env_remove("RUSTUP_TOOLCHAIN");
    }
    let status = command
        .status()
        .into_diagnostic()
        .wrap_err("run cargo build")?;
    if !status.success() {
        return Err(miette::miette!("cargo build failed for crate {crate_name} ({status})"));
    }
    Ok(())
}

/// The configuration file in the user's Cargo home, if there is one.
fn user_cargo_config() -> Option<PathBuf> {
    let cargo_home = registry_auth::cargo_home::<pnpm_config::Host>()?;
    ["config.toml", "config"]
        .map(|name| cargo_home.join(name))
        .into_iter()
        .find(|config| config.is_file())
}

/// Move the executables `names` from `release_dir` into `bin_dir`. One that
/// was not built, because the features it requires are off, is left out.
fn collect_executables(
    release_dir: &Path,
    bin_dir: &Path,
    names: Vec<String>,
) -> Result<Vec<String>> {
    fs::create_dir_all(bin_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("create {}", bin_dir.display()))?;
    let mut built = Vec::new();
    for name in names {
        let file_name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        let executable = release_dir.join(&file_name);
        if !executable.is_file() {
            continue;
        }
        fs::rename(&executable, bin_dir.join(&file_name))
            .into_diagnostic()
            .wrap_err_with(|| {
                format!("move {} into {}", executable.display(), bin_dir.display())
            })?;
        built.push(name);
    }
    if built.is_empty() {
        return Err(miette::miette!("the build produced no executables"));
    }
    Ok(built)
}

#[cfg(test)]
mod tests;
