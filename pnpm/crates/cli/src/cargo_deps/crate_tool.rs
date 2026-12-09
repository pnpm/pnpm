//! The [`CrateToolBuilder`] of the `pnpm` command: it resolves and builds the
//! `crate:` development dependencies of projects.

use super::{
    binary::{
        CrateRelease,
        ShippedLock,
        build_executables,
        check_shipped_lock,
        latest_release_versions,
        resolve_release,
        user_cargo_config,
    },
    lockfile::validate_package_identity,
};
use crate::{
    cli_args::reporter::CliReporter,
    package_specifier::RegistryPackageSpecifier,
};
use base64::{
    Engine as _,
    engine::general_purpose::STANDARD as BASE64_STANDARD,
};
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
};
use pnpm_config::Config;
use pnpm_crate_tool::{
    BuilderFuture,
    CrateResolution,
    CrateToolBuilder,
    FrozenStoreNeedsBuildError,
    LockedCrateTool,
    MANIFEST_FILE,
    ResolvedCrateTool,
    executable_path,
};
use pnpm_network::ThrottledClient;
use pnpm_store_dir::{
    CRATE_TOOL_CURRENT_FILE,
    current_crate_tool_generation,
    mark_crate_tool_used,
};
use ssri::{
    Algorithm,
    Integrity,
};
use std::{
    ffi::OsString,
    fs,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// Make the installs that follow resolve and build crates with `config`.
pub(crate) fn register(config: &'static Config, http_client: Arc<ThrottledClient>) {
    pnpm_crate_tool::set_builder(Arc::new(Builder { config, http_client }));
}

struct Builder {
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
}

impl CrateToolBuilder for Builder {
    fn resolve<'a>(
        &'a self,
        name: &'a str,
        requirement: &'a str,
    ) -> BuilderFuture<'a, ResolvedCrateTool> {
        Box::pin(self.resolve_tool(name, requirement))
    }

    fn latest_versions<'a>(
        &'a self,
        name: &'a str,
        requirements: &'a [&'a str],
    ) -> BuilderFuture<'a, Vec<Option<String>>> {
        Box::pin(async move {
            let versions =
                latest_release_versions(self.config, name, requirements, &self.http_client).await?;
            Ok(versions
                .into_iter()
                .map(|version| version.map(|version| version.to_string()))
                .collect())
        })
    }

    fn build<'a>(&'a self, tool: LockedCrateTool<'a>) -> BuilderFuture<'a, PathBuf> {
        Box::pin(self.build_tool(tool))
    }

    fn build_inputs(&self) -> String {
        pnpm_crypto_hash::create_short_hash(&build_platform())
    }
}

impl Builder {
    async fn resolve_tool(&self, name: &str, requirement: &str) -> Result<ResolvedCrateTool> {
        let specifier = RegistryPackageSpecifier {
            name: name.to_string(),
            version_spec: (!requirement.is_empty()).then(|| requirement.to_string()),
        };
        let release =
            resolve_release::<CliReporter>(self.config, &specifier, &self.http_client).await?;
        let work_dir = self.config.store_dir.unique_tmp_dir("crate-tool");
        check_shipped_lock::<CliReporter>(
            self.config,
            Arc::clone(&self.http_client),
            &release,
            &work_dir,
        )
        .await?;
        Ok(ResolvedCrateTool {
            version: release.version.to_string(),
            resolution: CrateResolution { integrity: checksum_integrity(&release.checksum)? },
        })
    }

    /// The directory of the build of `tool`, built unless an earlier install
    /// left it in the store. `--force` builds it again.
    async fn build_tool(&self, tool: LockedCrateTool<'_>) -> Result<PathBuf> {
        let release = locked_release(tool)?;
        if self.config.ignore_scripts {
            return Err(miette::miette!(
                "Building crate {} runs build scripts, which ignoreScripts forbids",
                release.name,
            ));
        }
        let index_url = self.config.cargo_index_url();
        let tool_dir = self.config.store_dir
            .crate_tools()
            .join(build_key(&build_platform(), index_url, &release));
        if !self.config.force
            && let Some(built_dir) = current_build(&tool_dir)
        {
            if !self.config.frozen_store {
                mark_crate_tool_used(&tool_dir)
                    .into_diagnostic()
                    .wrap_err_with(|| format!("mark {} as used", tool_dir.display()))?;
            }
            return Ok(built_dir);
        }
        if self.config.frozen_store {
            return Err(FrozenStoreNeedsBuildError {
                name: release.name.clone(),
                version: release.version.to_string(),
            }
            .into());
        }
        let staging_dir = self.config.store_dir.unique_tmp_dir("crate-tool");
        let built = self.build_into(&release, &staging_dir).await;
        let published = built.and_then(|()| publish_build(&staging_dir, &tool_dir));
        if staging_dir.exists() {
            let _ = fs::remove_dir_all(&staging_dir);
        }
        published
    }

    /// Build `release` into `out_dir`, with the [`MANIFEST_FILE`] that names
    /// its executables.
    async fn build_into(&self, release: &CrateRelease, out_dir: &Path) -> Result<()> {
        let bins = build_executables::<CliReporter>(
            self.config,
            Arc::clone(&self.http_client),
            release,
            (out_dir, ShippedLock::Required),
        )
        .await?;
        let bin: serde_json::Map<String, serde_json::Value> = bins
            .iter()
            .map(|name| (name.clone(), executable_path(name).into()))
            .collect();
        let manifest = serde_json::json!({
            "name": release.name,
            "version": release.version.to_string(),
            "bin": bin,
        });
        let path = out_dir.join(MANIFEST_FILE);
        fs::write(&path, serde_json::to_vec_pretty(&manifest).into_diagnostic()?)
            .into_diagnostic()
            .wrap_err_with(|| format!("write {}", path.display()))
    }
}

/// The build of a tool's directory that [`CRATE_TOOL_CURRENT_FILE`] names, if
/// it is complete.
///
/// Each build of a tool is a directory of its own that no install changes
/// or removes, so an install that found one can read it while `--force`
/// publishes another.
fn current_build(tool_dir: &Path) -> Option<PathBuf> {
    let name = current_crate_tool_generation(tool_dir)?;
    let built_dir = tool_dir.join(name);
    built_dir
        .join(MANIFEST_FILE)
        .is_file()
        .then_some(built_dir)
}

/// Move a finished build into `tool_dir` and make it the current one.
/// Returns its directory.
fn publish_build(staging_dir: &Path, tool_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(tool_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("create {}", tool_dir.display()))?;
    let name = staging_dir
        .file_name()
        .ok_or_else(|| {
            let staging_dir = staging_dir.display();
            miette::miette!("{staging_dir} names no directory")
        })?;
    let built_dir = tool_dir.join(name);
    fs::rename(staging_dir, &built_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("move the build into {}", built_dir.display()))?;
    let pointer = tool_dir.join(CRATE_TOOL_CURRENT_FILE);
    let staged_pointer =
        tool_dir.join(format!("{CRATE_TOOL_CURRENT_FILE}-{}", name.to_string_lossy()));
    fs::write(&staged_pointer, name.as_encoded_bytes())
        .and_then(|()| fs::rename(&staged_pointer, &pointer))
        .into_diagnostic()
        .wrap_err_with(|| format!("write {}", pointer.display()))?;
    mark_crate_tool_used(tool_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("mark {} as used", tool_dir.display()))?;
    Ok(built_dir)
}

/// The release the lockfile records for `tool`.
fn locked_release(tool: LockedCrateTool<'_>) -> Result<CrateRelease> {
    validate_package_identity(tool.name, tool.version)?;
    Ok(CrateRelease {
        name: tool.name.to_string(),
        version: parse_version(tool.name, tool.version)?,
        checksum: hex_checksum(tool.name, &tool.resolution.integrity)?,
    })
}

fn parse_version(name: &str, version: &str) -> Result<semver::Version> {
    semver::Version::parse(version)
        .into_diagnostic()
        .wrap_err_with(|| format!("parse the version of crate {name}"))
}

/// The name of the directory of a build in the store. Every input of the
/// build is part of it, and so is the `platform` the executables run on.
fn build_key(platform: &str, index_url: &str, release: &CrateRelease) -> String {
    let key = format!(
        "{platform}\0{index_url}\0{}\0{}\0{}",
        release.name, release.version, release.checksum,
    );
    pnpm_crypto_hash::create_short_hash(&key)
}

/// The environment variables that Cargo reads and that change what a build
/// produces, such as the target and the compiler flags. The target directory
/// is not one, since the build sets its own.
fn affects_build(name: &str) -> bool {
    let configured = ["CARGO_BUILD_", "CARGO_TARGET_", "CARGO_PROFILE_"]
        .iter()
        .any(|prefix| name.starts_with(prefix));
    let flags = matches!(name, "RUSTFLAGS" | "CARGO_ENCODED_RUSTFLAGS");
    (configured || flags) && !name.ends_with("TARGET_DIR")
}

/// The variables of `environment` that [`affects_build`], sorted. A value
/// that is not Unicode is kept byte for byte, escaped.
fn build_environment(environment: impl Iterator<Item = (OsString, OsString)>) -> String {
    let mut variables: Vec<String> = environment
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value)))
        .filter(|(name, _)| affects_build(name))
        .map(|(name, value)| format!("{name}={}", value.as_encoded_bytes().escape_ascii()))
        .collect();
    variables.sort();
    variables.join("\0")
}

/// The machine a build runs on, with its C library, and the user's Cargo
/// configuration and environment, which can pick another target or other
/// compiler flags.
fn build_platform() -> String {
    let libc = match pnpm_detect_libc::detect() {
        Some(pnpm_detect_libc::Implementation::Musl) => "musl",
        Some(pnpm_detect_libc::Implementation::Glibc) => "glibc",
        None => "",
    };
    let cargo_config = user_cargo_config()
        .map(fs::read)
        .and_then(Result::ok)
        .unwrap_or_default();
    format!(
        "{}\0{}\0{libc}\0{}\0{}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        cargo_config.escape_ascii(),
        build_environment(std::env::vars_os()),
    )
}

/// The integrity of an archive whose SHA-256 checksum the Cargo index lists
/// in hexadecimal.
fn checksum_integrity(checksum: &str) -> Result<Integrity> {
    Integrity::from_hex(checksum, Algorithm::Sha256)
        .into_diagnostic()
        .wrap_err_with(|| format!("parse the crate checksum {checksum:?}"))
}

/// The hexadecimal SHA-256 checksum that `integrity` holds, as the Cargo index
/// lists it.
fn hex_checksum(name: &str, integrity: &Integrity) -> Result<String> {
    integrity.hashes
        .iter()
        .find(|hash| hash.algorithm == Algorithm::Sha256)
        .filter(|hash| {
            BASE64_STANDARD
                .decode(&hash.digest)
                .is_ok_and(|digest| digest.len() == SHA256_LEN)
        })
        .map(|hash| Integrity { hashes: vec![hash.clone()] }.to_hex().1)
        .ok_or_else(|| {
            miette::miette!("pnpm-lock.yaml records no SHA-256 checksum for crate {name}")
        })
}

/// The length of a SHA-256 digest, in bytes.
const SHA256_LEN: usize = 32;

#[cfg(test)]
mod tests;
