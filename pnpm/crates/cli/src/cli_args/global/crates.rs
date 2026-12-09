//! Crates installed globally: the executables of a crate, built by
//! [`built_executables`] and linked into the global bin directory.
//!
//! A crate is not an npm package, so it is not a group. It has the layout of
//! one, a link in the global packages directory to its install directory,
//! which keeps the install directory from the orphan cleanup. The install
//! directory holds the executables and a [`CrateRecord`].

pub(super) use bins::check_crate_bin_conflicts;

use super::{
    cleanup::discard_install_dir_on_error,
    install::GlobalInstallTarget,
};
use crate::{
    State,
    cargo_deps::binary::{
        CrateRelease,
        installed_release,
        resolve_release,
    },
    cli_args::{
        dlx::crate_binary::built_executables,
        global_bin_lock::acquire_global_bin_lock,
    },
    package_specifier::{
        RegistryPackageSpecifier,
        RustupRequest,
        parse_crate_specifier,
    },
    shim_dispatch::native_shim_is_installed,
};
use bins::{
    check_bins_free,
    link_bins,
    remove_bin_slots,
};
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_config::Config;
use pnpm_global::{
    GlobalTool,
    bin_slot_exists,
    create_install_dir,
};
use pnpm_network::ThrottledClient;
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use pnpm_rust_toolchain::{
    InstalledRustup,
    install_rustup,
};
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    env::consts::EXE_SUFFIX,
    fs,
    io,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
};

/// What `pnpm add`, `pnpm remove`, and `pnpm ls` call a crate.
const PROTOCOL: &str = "crate:";

/// The prefix of a crate's link in the global packages directory. A group's
/// link is named by a hash, which has no dash.
const LINK_PREFIX: &str = "crate-";

const RECORD_FILE: &str = "crate.json";

/// The directory of an install directory that holds the executables.
const BIN_DIR: &str = "bin";

/// What an install directory records about the crate it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CrateRecord {
    name: String,
    version: String,
    /// The version requirement the crate was added with, which an update
    /// stays inside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    requirement: Option<String>,
    /// The executables, without the executable suffix.
    bins: Vec<String>,
    /// The version of the rustup the executables run with, for a crate
    /// added in a group with `rustup`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rustup: Option<String>,
}

/// What an install of a crate records beside the release it installs.
struct CrateInstall {
    requirement: Option<String>,
    rustup: Option<InstalledRustup>,
}

pub(super) struct InstalledCrate {
    record: CrateRecord,
    link: PathBuf,
}

/// `params` split into the names of the crates they select and the rest.
pub(super) fn split_crate_params(params: &[String]) -> miette::Result<(Vec<String>, Vec<String>)> {
    let mut crates = Vec::new();
    let mut others = Vec::new();
    for param in params {
        match parse_crate_specifier(param) {
            Some(specifier) => crates.push(specifier?.name),
            None => others.push(param.clone()),
        }
    }
    Ok((crates, others))
}

/// Cargo index names are unique whatever their case and whichever of `-` and
/// `_` they use.
fn link_path(global_pkg_dir: &Path, name: &str) -> PathBuf {
    let name = name.to_lowercase().replace('_', "-");
    global_pkg_dir.join(format!("{LINK_PREFIX}{name}"))
}

fn installed_crate(global_pkg_dir: &Path, name: &str) -> miette::Result<Option<InstalledCrate>> {
    read_installed(link_path(global_pkg_dir, name))
}

/// The crate installed behind `link`. `None` when there is none. A record
/// that cannot be read fails: the crate's bins are still linked.
fn read_installed(link: PathBuf) -> miette::Result<Option<InstalledCrate>> {
    let record_file = link.join(RECORD_FILE);
    let record = match fs::read(&record_file) {
        Ok(record) => record,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .into_diagnostic()
                .wrap_err_with(|| format!("read {}", record_file.display()));
        }
    };
    let record = serde_json::from_slice(&record)
        .into_diagnostic()
        .wrap_err_with(|| {
            format!("parse {}. Add the crate again to repair it", record_file.display())
        })?;
    Ok(Some(InstalledCrate { record, link }))
}

fn installed_crates(global_pkg_dir: &Path) -> miette::Result<Vec<InstalledCrate>> {
    let entries = match fs::read_dir(global_pkg_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(unreadable_dir(global_pkg_dir, error)),
    };
    let mut crates = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| unreadable_dir(global_pkg_dir, error))?;
        if entry
            .file_name()
            .to_string_lossy()
            .starts_with(LINK_PREFIX)
        {
            crates.extend(read_installed(entry.path())?);
        }
    }
    crates.sort_by(|a, b| a.record.name.cmp(&b.record.name));
    Ok(crates)
}

fn unreadable_dir(dir: &Path, error: io::Error) -> miette::Report {
    miette::Report::from_err(error).wrap_err(format!("read {}", dir.display()))
}

/// The installed crates `names` select. Fails with what `not_installed`
/// makes of the selector of a crate that is not installed.
pub(super) fn requested_crates(
    global_pkg_dir: &Path,
    names: &[String],
    not_installed: impl Fn(String) -> miette::Report,
) -> miette::Result<Vec<InstalledCrate>> {
    let mut crates: Vec<InstalledCrate> = Vec::new();
    for name in names {
        let installed = installed_crate(global_pkg_dir, name)?
            .ok_or_else(|| not_installed(format!("{PROTOCOL}{name}")))?;
        // Two spellings of one name select one crate.
        if crates
            .iter()
            .all(|selected| selected.link != installed.link)
        {
            crates.push(installed);
        }
    }
    Ok(crates)
}

/// Where `pnpm update -g` moves a crate to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CrateUpdate {
    /// The newest release the recorded requirement accepts.
    WithinRequirement,
    /// The newest stable release (`--latest`).
    Latest,
}

impl GlobalInstallTarget<'_> {
    /// The rustup the crates of a group run with, installed once for the
    /// group.
    pub(super) async fn install_rustup<Reporter: self::Reporter>(
        &self,
        request: &RustupRequest,
    ) -> miette::Result<InstalledRustup> {
        let http_client = State::new_http_client(self.base_config).map_err(miette::Report::new)?;
        Ok(install_rustup::<Reporter>(self.base_config, &http_client, request.version()).await?)
    }

    /// `pnpm add -g crate:<name>`: build the crate and link its executables
    /// into the global bin directory, to run with `rustup` when there is one.
    pub(super) async fn add_crate<Reporter: self::Reporter + 'static>(
        &self,
        specifier: &RegistryPackageSpecifier,
        rustup: Option<&InstalledRustup>,
    ) -> miette::Result<()> {
        let http_client = State::new_http_client(self.base_config).map_err(miette::Report::new)?;
        let release = resolve_release::<Reporter>(self.base_config, specifier, &http_client).await?;
        let version = release.version.to_string();
        let rustup = rustup.cloned();
        let install = CrateInstall { requirement: specifier.version_spec.clone(), rustup };
        self.install_crate::<Reporter>(http_client, &release, install).await?;
        report::<Reporter>(format!("Installed {PROTOCOL}{} {version} globally", release.name));
        Ok(())
    }

    /// `pnpm update -g`: move `installed` where `update` says, and link its
    /// executables again when one of them is gone.
    pub(super) async fn update_crate<Reporter: self::Reporter + 'static>(
        &self,
        installed: &InstalledCrate,
        update: CrateUpdate,
    ) -> miette::Result<()> {
        let CrateRecord {
            name, version, requirement, rustup, ..
        } = &installed.record;
        let version_spec = match update {
            CrateUpdate::WithinRequirement => requirement.clone(),
            CrateUpdate::Latest => None,
        };
        let specifier = RegistryPackageSpecifier { name: name.clone(), version_spec };
        let http_client = State::new_http_client(self.base_config).map_err(miette::Report::new)?;
        let release = self.update_target::<Reporter>(&specifier, version, &http_client).await?;
        let newest = release.version.to_string();
        // The rustup the crate was added with, installed again when the
        // store no longer has all of it.
        let rustup = match rustup {
            Some(rustup) => Some(
                install_rustup::<Reporter>(self.base_config, &http_client, Some(rustup)).await?,
            ),
            None => None,
        };
        if newest == *version && self.is_linked(installed) {
            report::<Reporter>(format!("{PROTOCOL}{name} is up to date at {version}"));
            return Ok(());
        }
        // A release outside the recorded requirement replaces it, so the
        // next update stays inside the new one.
        let requirement = match update {
            CrateUpdate::Latest if newest != *version => requirement
                .as_ref()
                .map(|_| format!("^{newest}")),
            _ => requirement.clone(),
        };
        let install = CrateInstall { requirement, rustup };
        self.install_crate::<Reporter>(http_client, &release, install).await?;
        report::<Reporter>(if newest == *version {
            format!("Linked {PROTOCOL}{name} {version} again")
        } else {
            format!("Updated {PROTOCOL}{name} from {version} to {newest}")
        });
        Ok(())
    }

    /// The release `specifier` resolves to, or the `installed` one when
    /// `minimumReleaseAge` holds the newest release back below it.
    async fn update_target<Reporter: self::Reporter>(
        &self,
        specifier: &RegistryPackageSpecifier,
        installed: &str,
        http_client: &ThrottledClient,
    ) -> miette::Result<CrateRelease> {
        let release = resolve_release::<Reporter>(self.base_config, specifier, http_client).await?;
        match semver::Version::parse(installed) {
            Ok(installed) if release.version < installed => {
                installed_release(self.base_config, &specifier.name, &installed, http_client).await
            }
            _ => Ok(release),
        }
    }

    /// Whether every executable of `installed` is in its install directory
    /// and has its slot in the global bin directory.
    fn is_linked(&self, installed: &InstalledCrate) -> bool {
        installed.record.bins
            .iter()
            .all(|bin| {
                bin_slot_exists(self.global_bin_dir, bin)
                    && native_shim_is_installed(self.global_bin_dir, bin)
                    && installed.link
                        .join(BIN_DIR)
                        .join(format!("{bin}{EXE_SUFFIX}"))
                        .is_file()
            })
    }

    async fn install_crate<Reporter: self::Reporter + 'static>(
        &self,
        http_client: Arc<ThrottledClient>,
        release: &CrateRelease,
        install: CrateInstall,
    ) -> miette::Result<()> {
        let built = built_executables::<Reporter>(self.base_config, http_client, release).await?;
        let record = CrateRecord {
            name: release.name.clone(),
            version: release.version.to_string(),
            requirement: install.requirement,
            bins: executable_names(&built)?,
            rustup: install.rustup.as_ref().map(|rustup| rustup.version.clone()),
        };
        fs::create_dir_all(self.global_pkg_dir)
            .into_diagnostic()
            .wrap_err("create the global packages directory")?;
        let _global_bin_lock = acquire_global_bin_lock(self.global_bin_dir)?;
        let previous = replaced_crate(self.global_pkg_dir, &record.name)?;
        check_bins_free(self.global_bin_dir, &record, previous.as_ref())?;
        let install_dir = create_install_dir(self.global_pkg_dir)
            .into_diagnostic()
            .wrap_err("create global install dir")?;
        discard_install_dir_on_error(&install_dir, write_install(&install_dir, &built, &record))?;
        let activation =
            CrateActivation { install_dir: &install_dir, record: &record, rustup: install.rustup };
        self.activate_crate(&activation, previous.as_ref())
    }

    /// Point the crate's link at its install directory and its bins at the
    /// link, over the install it replaces.
    fn activate_crate(
        &self,
        activation: &CrateActivation<'_>,
        previous: Option<&InstalledCrate>,
    ) -> miette::Result<()> {
        let record = activation.record;
        let link = link_path(self.global_pkg_dir, &record.name);
        let previous_dir = previous.and_then(|previous| fs::canonicalize(&previous.link).ok());
        // A bin that was linked as scripts is removed first: scripts and a
        // shim do not occupy the same files.
        let keeps_its_files = |bin: &&String| {
            record.bins.contains(bin) && native_shim_is_installed(self.global_bin_dir, bin)
        };
        let stale_bins = previous
            .iter()
            .flat_map(|previous| &previous.record.bins)
            .filter(|bin| !keeps_its_files(bin));
        remove_bin_slots(self.global_bin_dir, stale_bins)?;
        pnpm_fs::force_symlink_dir(activation.install_dir, &link)
            .into_diagnostic()
            .wrap_err_with(|| format!("link {}", link.display()))?;
        link_bins(self.global_bin_dir, &link, record, activation.rustup.as_ref())?;
        if let Some(previous_dir) = previous_dir {
            let _ = fs::remove_dir_all(previous_dir);
        }
        Ok(())
    }

    /// `pnpm remove -g crate:<name>`: remove the bins and the installs of
    /// `crates`.
    pub(super) fn remove_crates<Reporter: self::Reporter>(
        &self,
        crates: &[InstalledCrate],
    ) -> miette::Result<()> {
        if crates.is_empty() {
            return Ok(());
        }
        let _global_bin_lock = acquire_global_bin_lock(self.global_bin_dir)?;
        // Read again under the lock: an update that ran since the selection
        // may have changed the executables.
        for selected in crates {
            let Some(installed) = read_installed(selected.link.clone())? else { continue };
            remove_bin_slots(self.global_bin_dir, &installed.record.bins)?;
            let install_dir = fs::canonicalize(&installed.link).ok();
            pnpm_fs::remove_symlink_dir(&installed.link)
                .into_diagnostic()
                .wrap_err_with(|| format!("remove {}", installed.link.display()))?;
            if let Some(install_dir) = install_dir {
                let _ = fs::remove_dir_all(install_dir);
            }
            report::<Reporter>(format!("Removed {PROTOCOL}{}", installed.record.name));
        }
        Ok(())
    }

    pub(super) fn installed_crates(&self) -> miette::Result<Vec<InstalledCrate>> {
        installed_crates(self.global_pkg_dir)
    }
}

/// An install directory about to become the install of its crate.
struct CrateActivation<'a> {
    install_dir: &'a Path,
    record: &'a CrateRecord,
    rustup: Option<InstalledRustup>,
}

/// The install of the crate `name` that adding it again replaces.
///
/// Adding a crate again repairs a record that cannot be read. The bins that
/// install linked are then the executables in its install directory.
fn replaced_crate(global_pkg_dir: &Path, name: &str) -> miette::Result<Option<InstalledCrate>> {
    let unreadable = match installed_crate(global_pkg_dir, name) {
        Ok(installed) => return Ok(installed),
        Err(unreadable) => unreadable,
    };
    let link = link_path(global_pkg_dir, name);
    let Ok(bins) = executable_names(&link.join(BIN_DIR)) else { return Err(unreadable) };
    let record = CrateRecord {
        name: name.to_string(),
        version: String::new(),
        requirement: None,
        bins,
        rustup: None,
    };
    Ok(Some(InstalledCrate { record, link }))
}

/// The names of the executables in `bin_dir`, without the executable suffix.
fn executable_names(bin_dir: &Path) -> miette::Result<Vec<String>> {
    let entries = fs::read_dir(bin_dir).map_err(|error| unreadable_dir(bin_dir, error))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| unreadable_dir(bin_dir, error))?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        names.push(
            name.strip_suffix(EXE_SUFFIX)
                .unwrap_or(&name)
                .to_string(),
        );
    }
    names.sort();
    Ok(names)
}

fn write_install(install_dir: &Path, built: &Path, record: &CrateRecord) -> miette::Result<()> {
    let bin_dir = install_dir.join(BIN_DIR);
    fs::create_dir(&bin_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("create {}", bin_dir.display()))?;
    for bin in &record.bins {
        let file = format!("{bin}{EXE_SUFFIX}");
        fs::copy(built.join(&file), bin_dir.join(&file))
            .into_diagnostic()
            .wrap_err_with(|| format!("copy {file} into {}", bin_dir.display()))?;
    }
    let record_file = install_dir.join(RECORD_FILE);
    let record = serde_json::to_vec_pretty(record).into_diagnostic()?;
    fs::write(&record_file, record)
        .into_diagnostic()
        .wrap_err_with(|| format!("write {}", record_file.display()))
}

/// The crates `pnpm ls -g` lists beside the npm packages.
pub(crate) fn global_tools(config: &Config) -> miette::Result<Vec<GlobalTool>> {
    let Some(global_pkg_dir) = config.global_pkg_dir.as_deref() else { return Ok(Vec::new()) };
    let tools = installed_crates(global_pkg_dir)?
        .into_iter()
        .map(|installed| GlobalTool {
            name: format!("{PROTOCOL}{}", installed.record.name),
            version: installed.record.version,
            location: installed.link,
        })
        .collect();
    Ok(tools)
}

fn report<Reporter: self::Reporter>(message: String) {
    Reporter::emit(&LogEvent::Global(GlobalLog { level: LogLevel::Info, message }));
}

mod bins;

#[cfg(test)]
mod tests;
