//! The [`CrateToolBuilder`] of the `pnpm` command: it resolves and builds the
//! `crate:` development dependencies of projects.

use super::{
    binary::{
        BuildLock,
        CrateRelease,
        build_executables,
        resolve_build,
        resolve_release,
    },
    lockfile::{
        parse_lockfile,
        validate_package_identity,
    },
};
use crate::{
    cli_args::reporter::CliReporter,
    package_specifier::RegistryPackageSpecifier,
};
use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
};
use pnpm_config::Config;
use pnpm_crate_tool::{
    BuilderFuture,
    CrateToolBuilder,
    LockedCrateTool,
    MANIFEST_FILE,
    ResolvedCrateTool,
    executable_path,
};
use pnpm_lockfile::CrateResolution;
use pnpm_network::ThrottledClient;
use ssri::{
    Algorithm,
    Integrity,
};
use std::{
    fmt::Write as _,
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
        let build = resolve_build::<CliReporter>(
            self.config,
            Arc::clone(&self.http_client),
            &release,
            &work_dir,
        )
        .await?;
        let packages = parse_lockfile(&build.cargo_lock, self.config.cargo_index_url())
            .wrap_err_with(|| format!("read the Cargo.lock of crate {name}"))?;
        if let Some(git) = packages.git.first() {
            return Err(miette::miette!(
                "crate {name} depends on {} from a git repository, which a crate tool cannot",
                git.name,
            ));
        }
        let crates = packages.crates
            .into_iter()
            .map(|locked| {
                let integrity = checksum_integrity(&locked.checksum)?;
                Ok((format!("{}@{}", locked.name, locked.version), integrity))
            })
            .collect::<Result<_>>()?;
        Ok(ResolvedCrateTool {
            version: release.version.to_string(),
            resolution: CrateResolution {
                integrity: checksum_integrity(&release.checksum)?,
                bin: build.bins,
                crates,
            },
        })
    }

    /// The directory of the build of `tool`, built unless an earlier install
    /// left it in the store.
    async fn build_tool(&self, tool: LockedCrateTool<'_>) -> Result<PathBuf> {
        let release = locked_release(tool)?;
        let index_url = self.config.cargo_index_url();
        let built_dir = self.config.store_dir
            .crate_tools()
            .join(build_key(index_url, &release, tool.resolution));
        if built_dir.join(MANIFEST_FILE).is_file() {
            return Ok(built_dir);
        }
        let cargo_lock = pinned_cargo_lock(&release, tool.resolution, index_url)?;
        let staging_dir = self.config.store_dir.unique_tmp_dir("crate-tool");
        let built = self.build_into(&release, &cargo_lock, &staging_dir).await;
        let published = built.and_then(|()| publish_build(&staging_dir, &built_dir));
        if staging_dir.exists() {
            let _ = fs::remove_dir_all(&staging_dir);
        }
        published?;
        Ok(built_dir)
    }

    /// Build `release` into `out_dir`, with the [`MANIFEST_FILE`] that names
    /// its executables.
    async fn build_into(
        &self,
        release: &CrateRelease,
        cargo_lock: &str,
        out_dir: &Path,
    ) -> Result<()> {
        let bins = build_executables::<CliReporter>(
            self.config,
            Arc::clone(&self.http_client),
            release,
            (out_dir, BuildLock::Pinned(cargo_lock)),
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
/// first.
fn publish_build(staging_dir: &Path, built_dir: &Path) -> Result<()> {
    if let Some(parent) = built_dir.parent() {
        fs::create_dir_all(parent)
            .into_diagnostic()
            .wrap_err_with(|| format!("create {}", parent.display()))?;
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
/// build is part of it, and so is the platform the executables run on.
fn build_key(index_url: &str, release: &CrateRelease, resolution: &CrateResolution) -> String {
    let mut key = format!(
        "{}\0{}\0{index_url}\0{}\0{}\0{}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        release.name,
        release.version,
        release.checksum,
    );
    for (locked, integrity) in &resolution.crates {
        let _ = write!(key, "\0{locked}\0{integrity}");
    }
    pnpm_crypto_hash::create_short_hash(&key)
}

/// A `Cargo.lock` that lists `release` and the crates `resolution` locks,
/// without their dependencies, which Cargo fills in from those crates alone.
fn pinned_cargo_lock(
    release: &CrateRelease,
    resolution: &CrateResolution,
    index_url: &str,
) -> Result<String> {
    let source = pnpm_cargo_resolver::registry_source(index_url);
    let mut lock = String::from("version = 4\n");
    let _ = write!(
        lock,
        "\n[[package]]\nname = \"{}\"\nversion = \"{}\"\n",
        release.name, release.version,
    );
    for (locked, integrity) in &resolution.crates {
        let (name, version) = locked
            .rsplit_once('@')
            .ok_or_else(|| miette::miette!("invalid crate {locked:?} in pnpm-lock.yaml"))?;
        validate_package_identity(name, version)?;
        let version = parse_version(name, version)?;
        let checksum = hex_checksum(name, integrity)?;
        let _ = write!(
            lock,
            "\n[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"{source}\"\nchecksum = \"{checksum}\"\n",
        );
    }
    Ok(lock)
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
    match integrity.to_hex() {
        (Algorithm::Sha256, checksum) => Ok(checksum),
        _ => Err(miette::miette!("pnpm-lock.yaml records no SHA-256 checksum for crate {name}")),
    }
}

#[cfg(test)]
mod tests;
