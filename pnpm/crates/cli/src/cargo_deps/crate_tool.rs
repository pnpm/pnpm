//! The [`CrateToolBuilder`] of the `pnpm` command: it resolves and builds the
//! `crate:` development dependencies of projects.

use super::{
    binary::{
        CrateRelease,
        ShippedLock,
        build_executables,
        check_shipped_lock,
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
    LockedCrateTool,
    MANIFEST_FILE,
    ResolvedCrateTool,
    executable_path,
};
use pnpm_network::ThrottledClient;
use ssri::{
    Algorithm,
    Integrity,
};
use std::{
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

    fn build<'a>(&'a self, tool: LockedCrateTool<'a>) -> BuilderFuture<'a, PathBuf> {
        Box::pin(self.build_tool(tool))
    }
}

impl Builder {
    async fn resolve_tool(&self, name: &str, requirement: &str) -> Result<ResolvedCrateTool> {
        let specifier = RegistryPackageSpecifier {
            name: name.to_string(),
            version_spec: (!requirement.is_empty()).then(|| requirement.to_string()),
        };
        let release = resolve_release(self.config, &specifier, &self.http_client).await?;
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
        let index_url = self.config.cargo_index_url();
        let built_dir = self.config.store_dir
            .crate_tools()
            .join(build_key(&build_platform(), index_url, &release));
        if !self.config.force && built_dir.join(MANIFEST_FILE).is_file() {
            return Ok(built_dir);
        }
        if self.config.frozen_store {
            return Err(miette::miette!(
                code = "ERR_PNPM_FROZEN_STORE_NEEDS_BUILD",
                "Cannot build crate {} {} because the store is read-only (frozenStore is enabled)",
                release.name,
                release.version,
            ));
        }
        let staging_dir = self.config.store_dir.unique_tmp_dir("crate-tool");
        let built = self.build_into(&release, &staging_dir).await;
        let published =
            built.and_then(|()| publish_build(&staging_dir, &built_dir, self.config.force));
        if staging_dir.exists() {
            let _ = fs::remove_dir_all(&staging_dir);
        }
        published?;
        Ok(built_dir)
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

/// Move a finished build into the store, unless another install got there
/// first. `replace` drops the build already there.
fn publish_build(staging_dir: &Path, built_dir: &Path, replace: bool) -> Result<()> {
    if let Some(parent) = built_dir.parent() {
        fs::create_dir_all(parent)
            .into_diagnostic()
            .wrap_err_with(|| format!("create {}", parent.display()))?;
    }
    if replace {
        match fs::remove_dir_all(built_dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .into_diagnostic()
                    .wrap_err_with(|| format!("remove {}", built_dir.display()));
            }
        }
    }
    match fs::rename(staging_dir, built_dir) {
        Ok(()) => Ok(()),
        Err(_) if built_dir.join(MANIFEST_FILE).is_file() => Ok(()),
        Err(error) => Err(error)
            .into_diagnostic()
            .wrap_err_with(|| format!("move the build into {}", built_dir.display())),
    }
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

/// The machine a build runs on, with its C library, and the user's Cargo
/// configuration, which can pick another target or other compiler flags.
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
        "{}\0{}\0{libc}\0{}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        String::from_utf8_lossy(&cargo_config),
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
