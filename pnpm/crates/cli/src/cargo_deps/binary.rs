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
    release_age::{
        ReleaseAgePolicy,
        Selection,
    },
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
use pnpm_cargo_resolver::IndexRelease;
use pnpm_config::Config;
use pnpm_network::ThrottledClient;
use pnpm_reporter::Reporter;
use serde::Deserialize;
use std::{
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
/// requirement accepts and that `minimumReleaseAge` allows.
pub(crate) async fn resolve_release<Reporter: self::Reporter>(
    config: &Config,
    specifier: &RegistryPackageSpecifier,
    http_client: &ThrottledClient,
) -> Result<CrateRelease> {
    let (_, releases) = matching_releases(config, specifier, http_client).await?;
    let release = select_release(config, &specifier.name, releases)?.report::<Reporter>();
    crate_release(specifier, release)
}

/// The release an update of a crate installed at `installed` moves to.
///
/// - The installed release, even a yanked one, when `minimumReleaseAge`
///   holds back a release at least as new as it and the pick is older. An
///   update never rolls a tool back for the age check alone, so it fails
///   if the index no longer lists the installed release.
/// - Otherwise the release [`resolve_release`] picks.
///
/// The selection's age warning is left for the caller to report once it
/// knows the update installs the release.
pub(crate) async fn update_release(
    config: &Config,
    specifier: &RegistryPackageSpecifier,
    installed: &str,
    http_client: &ThrottledClient,
) -> Result<Selection<CrateRelease>> {
    let name = &specifier.name;
    let installed = semver::Version::parse(installed).ok();
    let (index_file, releases) = matching_releases(config, specifier, http_client).await?;
    let Some(policy) = ReleaseAgePolicy::from_config(config)? else {
        return Selection::unwarned(releases.into_iter().next())
            .try_map(|release| crate_release(specifier, release));
    };
    let newest = releases.first().map(|release| release.version.clone());
    let selection = policy.select(name, releases)?;
    let picked = selection.release.as_ref().map(|release| &release.version);
    let held_back_from = |installed: &semver::Version| {
        picked.is_some_and(|picked| picked < installed)
            && newest
                .as_ref()
                .is_some_and(|newest| newest >= installed)
    };
    let selection = match &installed {
        Some(installed) if held_back_from(installed) => {
            policy.keep(name, installed_release(name, &index_file, installed)?)
        }
        _ => selection,
    };
    selection.try_map(|release| crate_release(specifier, release))
}

/// The installed release that an update keeps. An error when the index no
/// longer lists it, as the update would otherwise roll the tool back.
fn installed_release(
    name: &str,
    index_file: &str,
    installed: &semver::Version,
) -> Result<IndexRelease> {
    pnpm_cargo_resolver::exact_release(name, index_file, installed)?.ok_or_else(|| {
        miette::miette!(
            help = format!("Wait until a newer release is older, or add crate:{name} to minimumReleaseAgeExclude"),
            "the Cargo index does not list crate {name} {installed}, and every newer release is younger than minimumReleaseAge allows",
        )
    })
}

/// The crate's sparse-index entry and the releases in it that `specifier`
/// accepts. The requirement is parsed before the index is fetched, so a
/// malformed one fails without a request.
async fn matching_releases(
    config: &Config,
    specifier: &RegistryPackageSpecifier,
    http_client: &ThrottledClient,
) -> Result<(String, Vec<IndexRelease>)> {
    let name = &specifier.name;
    let requirement = specifier.version_spec
        .as_deref()
        .map(version_requirement)
        .transpose()
        .into_diagnostic()?;
    let auth_headers = cargo_auth_headers(config)?;
    let index_file = fetch_crate_index_file(config, &auth_headers, name, http_client).await?;
    let releases = pnpm_cargo_resolver::matching_releases(name, &index_file, requirement.as_ref())?;
    Ok((index_file, releases))
}

/// For each of `requirements`, the newest release of `name` it accepts and
/// that `minimumReleaseAge` allows, read from one fetch of the Cargo index
/// without downloading a `.crate` archive. An empty requirement accepts the
/// newest stable release.
pub(crate) async fn latest_release_versions(
    config: &Config,
    name: &str,
    requirements: &[&str],
    http_client: &ThrottledClient,
) -> Result<Vec<Option<semver::Version>>> {
    let requirements = requirements
        .iter()
        .map(|requirement| match *requirement {
            // `*` accepts no prerelease, so a crate with only prereleases
            // has no newest stable release.
            "" => Ok(semver::VersionReq::STAR),
            requirement => version_requirement(requirement),
        })
        .collect::<Result<Vec<_>, _>>()
        .into_diagnostic()?;
    let auth_headers = cargo_auth_headers(config)?;
    let index_file = fetch_crate_index_file(config, &auth_headers, name, http_client).await?;
    let picks: Vec<Result<Option<semver::Version>>> = requirements
        .iter()
        .map(|requirement| {
            let releases =
                pnpm_cargo_resolver::matching_releases(name, &index_file, Some(requirement))?;
            Ok(select_release(config, name, releases)?.release.map(|release| release.version))
        })
        .collect();
    // A requirement whose releases `minimumReleaseAge` all refuses has no
    // pick, unless no requirement has one.
    if picks
        .iter()
        .any(|pick| matches!(pick, Ok(Some(_))))
    {
        return Ok(picks
            .into_iter()
            .map(Result::ok)
            .map(Option::flatten)
            .collect());
    }
    picks.into_iter().collect()
}

fn select_release(config: &Config, name: &str, releases: Vec<IndexRelease>) -> Result<Selection> {
    match ReleaseAgePolicy::from_config(config)? {
        Some(policy) => policy.select(name, releases),
        None => Ok(Selection::unwarned(releases.into_iter().next())),
    }
}

fn crate_release(
    specifier: &RegistryPackageSpecifier,
    release: Option<IndexRelease>,
) -> Result<CrateRelease> {
    let name = &specifier.name;
    let release = release.ok_or_else(|| match &specifier.version_spec {
        Some(version_spec) => miette::miette!("crate {name} has no version {version_spec}"),
        None => miette::miette!("crate {name} has no version to install"),
    })?;
    Ok(CrateRelease { name: name.clone(), version: release.version, checksum: release.checksum })
}

/// A complete version names that release alone, as it does for `cargo
/// install`. Anything else is a requirement.
fn version_requirement(version_spec: &str) -> Result<semver::VersionReq, semver::Error> {
    match semver::Version::parse(version_spec) {
        Ok(version) => semver::VersionReq::parse(&format!("={version}")),
        Err(_) => semver::VersionReq::parse(version_spec),
    }
}

/// Whether a crate must ship the `Cargo.lock` its build compiles against.
/// A build uses the shipped one, as `cargo install --locked` does. Without
/// one, the crate's dependencies are resolved when it is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShippedLock {
    Optional,
    Required,
}

/// Build `release` and put its executables into [`BIN_DIR`] of `out_dir`.
/// Returns their names, without the executable suffix.
///
/// A build is refused under `ignoreScripts`: it runs build scripts.
pub(crate) async fn build_executables<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    release: &CrateRelease,
    (out_dir, lock): (&Path, ShippedLock),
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
    (build_dir, lock): (&Path, ShippedLock),
    bin_dir: &Path,
) -> Result<Vec<String>> {
    unpack_sources::<Reporter>(config, Arc::clone(&http_client), release, build_dir).await?;
    let build_dir = dunce::canonicalize(build_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("resolve {}", build_dir.display()))?;
    match lock {
        ShippedLock::Optional => {}
        ShippedLock::Required => require_shipped_lock(&build_dir, release)?,
    }
    let manifest = build_dir.join("Cargo.toml");
    install_dependencies::<Reporter>(config, http_client, &build_dir, &manifest).await?;
    let cargo = toolchain::program("cargo", &build_dir, Some(&build_dir));
    let crate_name = release.name.clone();
    let executables = tokio::task::spawn_blocking(move || {
        let artifacts = compile(&cargo, &build_dir, &crate_name)?;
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

/// Check that `release` ships the `Cargo.lock` a build with
/// [`ShippedLock::Required`] needs. Works in `work_dir`, which is removed
/// afterwards. The download stays in the store for the build.
pub(crate) async fn check_shipped_lock<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    release: &CrateRelease,
    work_dir: &Path,
) -> Result<()> {
    let build_dir = work_dir.join("build");
    let checked = unpack_sources::<Reporter>(config, http_client, release, &build_dir)
        .await
        .and_then(|()| require_shipped_lock(&build_dir, release));
    let _ = fs::remove_dir_all(work_dir);
    checked
}

fn require_shipped_lock(build_dir: &Path, release: &CrateRelease) -> Result<()> {
    if build_dir.join("Cargo.lock").is_file() {
        return Ok(());
    }
    Err(miette::miette!(
        "crate {} {} is published without a Cargo.lock, so pnpm cannot lock the crates its build compiles",
        release.name,
        release.version,
    ))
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
fn compile(cargo: &Path, build_dir: &Path, crate_name: &str) -> Result<String> {
    let mut command = Command::new(cargo);
    command.args(["build", "--release", "--locked", "--offline", "--bins"]);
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
pub(super) fn user_cargo_config() -> Option<PathBuf> {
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
