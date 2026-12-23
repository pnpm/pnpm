//! `pnpm dlx crate:<name>`: an executable of a crate, built from the
//! crate's sources and kept in the dlx cache.

use super::{
    DlxError,
    DlxProgram,
    DlxSpawn,
    cache::{
        dlx_command_cache_dir,
        get_prepare_dir,
        get_valid_cache_dir,
    },
    exit_unless_success,
    run_bin,
};
use crate::{
    cargo_deps::binary::{
        BIN_DIR,
        CrateRelease,
        ShippedLock,
        build_executables,
        resolve_release,
    },
    package_specifier::{
        RegistryPackageSpecifier,
        parse_crate_specifier,
    },
    state::State,
};
use miette::{
    IntoDiagnostic,
    WrapErr,
};
use pnpm_config::Config;
use pnpm_crypto_hash::create_short_hash;
use pnpm_network::ThrottledClient;
use pnpm_reporter::Reporter;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
    sync::Arc,
    time::SystemTime,
};

/// The link, in a command's cache directory, to the directory the crate was
/// built into.
const CACHE_LINK: &str = "pkg";

/// A crate whose executable the command runs.
pub(super) struct CrateTool<'a> {
    specifier: RegistryPackageSpecifier,
    /// The executable to run, when `--package` named the crate and the
    /// command named the executable.
    executable: Option<&'a str>,
}

/// The crate the command names, if it names one.
pub(super) fn crate_tool<'a>(
    package: &'a [String],
    bin_command: &'a str,
) -> Option<miette::Result<CrateTool<'a>>> {
    let (specifier, executable) = match package {
        [] => (bin_command, None),
        [specifier] => (specifier.as_str(), Some(bin_command)),
        _ => return None,
    };
    let specifier = parse_crate_specifier(specifier)?;
    Some(specifier.map(|specifier| CrateTool { specifier, executable }))
}

pub(super) async fn run_crate<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    tool: CrateTool<'_>,
    args: &[String],
    spawn: &DlxSpawn<'_>,
) -> miette::Result<()> {
    let http_client = State::new_http_client(config).map_err(miette::Report::new)?;
    let release = resolve_release::<Reporter>(config, &tool.specifier, &http_client).await?;
    let bin_dir = built_executables::<Reporter>(config, http_client, &release).await?;
    let command = match tool.executable {
        Some(executable) => executable.to_string(),
        None => only_executable(&bin_dir, &release.name)?,
    };
    let executable = bin_dir.join(format!("{command}{}", std::env::consts::EXE_SUFFIX));
    // A shell finds the executables on `PATH`: its command is a line, not
    // the name of one.
    let program = if spawn.shell_mode {
        DlxProgram::Named(&command)
    } else if executable.is_file() {
        DlxProgram::Provisioned { command: &command, executable: &executable }
    } else {
        return Err(DlxError::CommandNotFound { command }.into());
    };
    let status = run_bin(program, args, vec![bin_dir], spawn)?;
    exit_unless_success(status);
    Ok(())
}

/// The directory holding the executables of `release`, which are built
/// unless an earlier command built them and the dlx cache still has them.
pub(crate) async fn built_executables<Reporter: self::Reporter + 'static>(
    config: &'static Config,
    http_client: Arc<ThrottledClient>,
    release: &CrateRelease,
) -> miette::Result<PathBuf> {
    let built = match cached_build(config, release)? {
        Ok(built) => built,
        Err(prepare_dir) => {
            let out = (prepare_dir.as_path(), ShippedLock::Optional);
            let built = build_executables::<Reporter>(config, http_client, release, out)
                .await
                .and_then(|_| publish_build(config, release, &prepare_dir));
            if built.is_err() {
                let _ = fs::remove_dir_all(&prepare_dir);
            }
            built?;
            prepare_dir
        }
    };
    Ok(built.join(BIN_DIR))
}

/// The directory an earlier command built `release` into, or else the
/// directory to build it into.
fn cached_build(
    config: &Config,
    release: &CrateRelease,
) -> miette::Result<Result<PathBuf, PathBuf>> {
    let command_dir = command_cache_dir(config, release)?;
    let cached = get_valid_cache_dir(
        &command_dir.join(CACHE_LINK),
        config.dlx_cache_max_age,
        SystemTime::now(),
    )
    .filter(|cached| cached.join(BIN_DIR).is_dir());
    Ok(cached.ok_or_else(|| {
        get_prepare_dir(&command_dir, SystemTime::now(), pnpm_fs::process_id())
    }))
}

fn publish_build(
    config: &Config,
    release: &CrateRelease,
    prepare_dir: &Path,
) -> miette::Result<()> {
    let link = command_cache_dir(config, release)?.join(CACHE_LINK);
    pnpm_fs::force_symlink_dir(prepare_dir, &link)
        .map(drop)
        .into_diagnostic()
        .wrap_err_with(|| format!("link {}", link.display()))
}

/// A release is built once whatever requirement selected it. The index is
/// part of the key: another one may serve other dependencies for it.
fn command_cache_dir(config: &Config, release: &CrateRelease) -> miette::Result<PathBuf> {
    let CrateRelease { name, version, checksum } = release;
    let index_url = config.cargo_index_url();
    dlx_command_cache_dir(
        config,
        &create_short_hash(&format!("crate\0{index_url}\0{name}\0{version}\0{checksum}")),
    )
}

/// The executable a command that names only the crate runs: the one named
/// after the crate, or else the only one the crate has.
fn only_executable(bin_dir: &Path, crate_name: &str) -> miette::Result<String> {
    let mut names = fs::read_dir(bin_dir)
        .into_diagnostic()
        .wrap_err_with(|| format!("read {}", bin_dir.display()))?
        .flatten()
        .map(|entry| entry.file_name())
        .map(std::ffi::OsString::into_string)
        .filter_map(Result::ok)
        .map(|name| {
            name.strip_suffix(std::env::consts::EXE_SUFFIX)
                .unwrap_or(&name)
                .to_string()
        })
        .collect::<Vec<_>>();
    names.sort();
    if names
        .iter()
        .any(|name| name == crate_name)
    {
        return Ok(crate_name.to_string());
    }
    if let [name] = names.as_slice() {
        return Ok(name.clone());
    }
    let names = names.join(", ");
    Err(miette::miette!(
        "crate {crate_name} has more than one executable: {names}. Name the crate with --package and run one of them."
    ))
}
