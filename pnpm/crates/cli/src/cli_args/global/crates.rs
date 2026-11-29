//! Crates installed globally: the executables of a crate, built by
//! [`built_executables`] and linked into the global bin directory.
//!
//! A crate is not an npm package, so it is not a group. It has the layout of
//! one, a link in the global packages directory to its install directory,
//! which keeps the install directory from the orphan cleanup. The install
//! directory holds the executables and a [`CrateRecord`].

use super::{
    CmdShimHost,
    GlobalError,
    LinkBinsOptions,
    cleanup::discard_install_dir_on_error,
    install::GlobalInstallTarget,
    remove::FsGlobalRemoval,
    shims::package_bin_providers,
};
use crate::{
    State,
    cargo_deps::binary::{
        CrateRelease,
        resolve_release,
    },
    cli_args::{
        dlx::crate_binary::built_executables,
        global_bin_lock::acquire_global_bin_lock,
    },
    package_specifier::{
        RegistryPackageSpecifier,
        parse_crate_specifier,
    },
};
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_cmd_shim::{
    PackageBinSource,
    link_bins_of_packages_with_excludes,
};
use pnpm_config::Config;
use pnpm_global::{
    GlobalBinConflictError,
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
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    collections::HashSet,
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
    /// `pnpm add -g crate:<name>`: build the crate and link its executables
    /// into the global bin directory.
    pub(super) async fn add_crate<Reporter: self::Reporter + 'static>(
        &self,
        specifier: &RegistryPackageSpecifier,
    ) -> miette::Result<()> {
        let http_client = State::new_http_client(self.base_config).map_err(miette::Report::new)?;
        let release = resolve_release(self.base_config, specifier, &http_client).await?;
        let version = release.version.to_string();
        let requirement = specifier.version_spec.clone();
        self.install_crate::<Reporter>(http_client, &release, requirement).await?;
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
        let CrateRecord { name, version, requirement, .. } = &installed.record;
        let version_spec = match update {
            CrateUpdate::WithinRequirement => requirement.clone(),
            CrateUpdate::Latest => None,
        };
        let specifier = RegistryPackageSpecifier { name: name.clone(), version_spec };
        let http_client = State::new_http_client(self.base_config).map_err(miette::Report::new)?;
        let release = resolve_release(self.base_config, &specifier, &http_client).await?;
        let newest = release.version.to_string();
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
        self.install_crate::<Reporter>(http_client, &release, requirement).await?;
        report::<Reporter>(if newest == *version {
            format!("Linked {PROTOCOL}{name} {version} again")
        } else {
            format!("Updated {PROTOCOL}{name} from {version} to {newest}")
        });
        Ok(())
    }

    /// Whether every executable of `installed` is in its install directory
    /// and has its slot in the global bin directory.
    fn is_linked(&self, installed: &InstalledCrate) -> bool {
        installed.record.bins
            .iter()
            .all(|bin| {
                bin_slot_exists(self.global_bin_dir, bin)
                    // What a command prompt runs.
                    && (!cfg!(windows)
                        || self.global_bin_dir
                            .join(format!("{bin}.cmd"))
                            .is_file())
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
        requirement: Option<String>,
    ) -> miette::Result<()> {
        let built = built_executables::<Reporter>(self.base_config, http_client, release).await?;
        let record = CrateRecord {
            name: release.name.clone(),
            version: release.version.to_string(),
            requirement,
            bins: executable_names(&built)?,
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
        self.activate_crate(&install_dir, &record, previous.as_ref())
    }

    /// Point the crate's link at `install_dir` and its bins at the link,
    /// over the install it replaces.
    fn activate_crate(
        &self,
        install_dir: &Path,
        record: &CrateRecord,
        previous: Option<&InstalledCrate>,
    ) -> miette::Result<()> {
        let link = link_path(self.global_pkg_dir, &record.name);
        let previous_dir = previous.and_then(|previous| fs::canonicalize(&previous.link).ok());
        let stale_bins = previous
            .iter()
            .flat_map(|previous| &previous.record.bins)
            .filter(|bin| !record.bins.contains(bin));
        remove_bin_slots(self.global_bin_dir, stale_bins)?;
        pnpm_fs::force_symlink_dir(install_dir, &link)
            .into_diagnostic()
            .wrap_err_with(|| format!("link {}", link.display()))?;
        link_bins_of_packages_with_excludes::<CmdShimHost>(
            &[bin_source(link, record)],
            self.global_bin_dir,
            &HashSet::new(),
            &LinkBinsOptions::default(),
        )
        .map_err(miette::Report::new)
        .wrap_err("link the executables of the crate")?;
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
    let record =
        CrateRecord { name: name.to_string(), version: String::new(), requirement: None, bins };
    Ok(Some(InstalledCrate { record, link }))
}

/// A crate takes no bin slot that anything else holds: it has no name of its
/// own to claim one with, as a package has for the bin named after it.
fn check_bins_free(
    global_bin_dir: &Path,
    record: &CrateRecord,
    previous: Option<&InstalledCrate>,
) -> miette::Result<()> {
    let taken = record.bins
        .iter()
        .filter(|bin| !previous.is_some_and(|previous| previous.record.bins.contains(bin)))
        .find(|bin| bin_slot_exists(global_bin_dir, bin));
    match taken {
        Some(bin) => {
            Err(GlobalError::CrateBinConflict { name: record.name.clone(), bin: bin.clone() }.into(
            ))
        }
        None => Ok(()),
    }
}

/// Fail when a package being installed globally brings a bin that an
/// installed crate holds.
pub(super) fn check_crate_bin_conflicts(
    global_pkg_dir: &Path,
    packages: &[PackageBinSource],
) -> miette::Result<()> {
    let providers = package_bin_providers(packages);
    if providers.is_empty() {
        return Ok(());
    }
    for installed in installed_crates(global_pkg_dir)? {
        let Some(bin) = installed.record.bins
            .iter()
            .find(|bin| providers.contains_key(*bin))
        else {
            continue;
        };
        let alias = format!("{PROTOCOL}{}", installed.record.name);
        return Err(GlobalBinConflictError {
            bin_name: bin.clone(),
            conflict_display: format!(r#""{alias}""#),
            alias,
        }
        .into());
    }
    Ok(())
}

fn remove_bin_slots<'a>(
    global_bin_dir: &Path,
    bins: impl IntoIterator<Item = &'a String>,
) -> miette::Result<()> {
    for bin in bins {
        let slot = global_bin_dir.join(bin);
        <CmdShimHost as FsGlobalRemoval>::remove_bin_slot(&slot)
            .into_diagnostic()
            .wrap_err_with(|| format!("remove {}", slot.display()))?;
    }
    Ok(())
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

/// The executables of the crate at `link` as the bins of a package, which is
/// what links bins into the global bin directory.
fn bin_source(link: PathBuf, record: &CrateRecord) -> PackageBinSource {
    let bins: serde_json::Map<String, serde_json::Value> = record.bins
        .iter()
        .map(|bin| (bin.clone(), format!("{BIN_DIR}/{bin}{EXE_SUFFIX}").into()))
        .collect();
    let manifest = serde_json::json!({ "name": record.name, "bin": bins });
    PackageBinSource::new(link, Arc::new(manifest))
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

#[cfg(test)]
mod tests;
