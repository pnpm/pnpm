//! Dispatching the Rust tools to the toolchain a project's rustup
//! toolchain file names.
//!
//! The shims stand for the pseudo-package [`RUST_SHIM_PACKAGE`]. A
//! toolchain file selects only a release the Rust project signed, so the
//! toolchain is installed and run without the trust gate. It is installed
//! into the store pnpm's own configuration names, never one the project
//! does. Where no toolchain file applies, the toolchain `pnpm add -g rust`
//! installed runs, and without one the shim steps aside for the next
//! program of its name on `PATH`, such as a rustup proxy.
//!
//! What a tool is run with depends on whether the shims
//! [stand in for rustup](stands_in_for_rustup):
//!
//! - Where they do, `RUSTUP_TOOLCHAIN` is the toolchain's rustup name and
//!   `RUSTUP_HOME` the [rustup home](pnpm_rust_toolchain::NamedToolchain)
//!   that holds it, so a tool that reads the two finds the toolchain where
//!   rustup would keep it. The shims are first on `PATH`, as rustup's
//!   proxies are, so a tool run without the two takes the toolchain of its
//!   own directory.
//! - Otherwise `RUSTUP_TOOLCHAIN` is the toolchain's directory, which a
//!   rustup proxy runs, and the toolchain's `bin` is first on `PATH`.

use super::{
    Candidate,
    ShimInvocation,
    run_program::{
        exec_program_with_bin_dirs,
        exec_program_with_env,
    },
};
use pnpm_config::Config;
use pnpm_crypto_hash::create_hex_hash_bytes;
use pnpm_reporter::{
    LogEvent,
    Reporter,
};
use pnpm_rust_toolchain::{
    Channel,
    InstalledToolchain,
    NamedToolchain,
    ToolchainRequest,
    accumulated_request,
    expire_resolution,
    find_toolchain_file,
    install_toolchain,
    installed_release,
    installed_toolchain,
    lock_toolchain_name,
    name_toolchain,
    named_toolchain,
    parse_toolchain_name,
    read_toolchain_file,
};
use std::{
    ffi::{
        OsStr,
        OsString,
    },
    io,
    path::{
        Path,
        PathBuf,
    },
};

/// The package `pnpm shim add` takes for the Rust tools, and the key of
/// their `globalShims` entry.
pub(crate) const RUST_SHIM_PACKAGE: &str = "rust";

/// The tools a Rust toolchain installs that the shims stand for, and
/// [`RUSTUP`].
pub(crate) const RUST_SHIM_BINS: &[&str] =
    &["cargo", "cargo-clippy", "cargo-fmt", "clippy-driver", "rustc", "rustdoc", "rustfmt", RUSTUP];

/// The shim that answers for rustup on a machine without it. See
/// [`super::rustup`].
pub(super) const RUSTUP: &str = "rustup";

/// Where toolchain installs anchor their configuration, for the same
/// reason as [`super::runtime_env::RUNTIME_ENVS_DIR_NAME`].
const RUST_ENVS_DIR_NAME: &str = "global-shim-rust";

/// The file in the global bin directory that names the toolchain
/// `pnpm add -g rust` installed, in the plain `rust-toolchain` format.
const GLOBAL_TOOLCHAIN_FILE: &str = ".pnpm-rust-toolchain";

/// The toolchain `pnpm add -g rust` installed for the shims in `bin_dir`.
pub(crate) fn global_toolchain(bin_dir: &Path) -> Option<ToolchainRequest> {
    read_toolchain_file(&bin_dir.join(GLOBAL_TOOLCHAIN_FILE)).ok()?.ok()
}

/// Make `channel` the toolchain the shims in `bin_dir` run outside a
/// project that names one.
pub(crate) fn record_global_toolchain(bin_dir: &Path, channel: &Channel) -> io::Result<()> {
    pnpm_fs::write_atomic(&bin_dir.join(GLOBAL_TOOLCHAIN_FILE), format!("{channel}\n").as_bytes())
}

/// Forget the global toolchain. Reports whether one was recorded.
pub(crate) fn remove_global_toolchain(bin_dir: &Path) -> io::Result<bool> {
    match std::fs::remove_file(bin_dir.join(GLOBAL_TOOLCHAIN_FILE)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Run the toolchain `pnpm add -g rust` installed, for an invocation no
/// project or rustup selection applies to, or the next `name` on `PATH`
/// when there is none.
pub(super) fn run_global_rust(
    shim: &ShimInvocation<'_>,
    args: &[OsString],
    state_dir: &Path,
) -> i32 {
    match global_toolchain(shim.bin_dir) {
        Some(request) => run_rust_toolchain(shim, state_dir, &request, shim.name, args),
        None => run_next_on_path(shim, args),
    }
}

/// Install the toolchain `request` names into the store the shims run it
/// from, which pnpm's own configuration names.
pub(crate) async fn install_for_shims<Reporter: self::Reporter>(
    request: &ToolchainRequest,
) -> miette::Result<InstalledToolchain> {
    let state_dir = super::settings::trusted_shim_settings().state_dir;
    let config = trusted_rust_config(&state_dir)?;
    let client = crate::State::new_http_client(&config).map_err(miette::Report::new)?;
    install_toolchain::<Reporter>(&config, &client, request).await.map_err(miette::Report::new)
}

/// The release `request` last resolved to for the shims, and where it is
/// installed.
pub(crate) fn installed_release_for_shims(
    request: &ToolchainRequest,
) -> Option<(Channel, InstalledToolchain)> {
    let state_dir = super::settings::trusted_shim_settings().state_dir;
    installed_release(&trusted_rust_config(&state_dir).ok()?, request)
}

/// Make the next install of `request` for the shims ask the distribution
/// server which release a moving channel is now.
pub(crate) fn expire_for_shims(request: &ToolchainRequest) -> miette::Result<()> {
    let state_dir = super::settings::trusted_shim_settings().state_dir;
    expire_resolution(&trusted_rust_config(&state_dir)?, request);
    Ok(())
}

/// Who decides the toolchain a Rust tool run in some directory uses.
pub(super) enum RustSelection {
    /// The nearest toolchain file names a toolchain pnpm installs.
    Managed(Candidate),
    /// rustup does: the nearest toolchain file is one rustup handles itself,
    /// or a directory override (`rustup override set`) at or below the
    /// file's directory applies, which rustup ranks above the file.
    Rustup,
    /// Nothing about the directory does, so the machine's default applies.
    Unpinned,
}

/// Who decides the toolchain for `cwd`, reading the nearest toolchain file
/// at or above it and rustup's directory overrides in `rustup_settings`.
pub(super) fn find_rust_candidate(cwd: &Path, rustup_settings: Option<&Path>) -> RustSelection {
    let override_dir = rustup_settings.and_then(|settings| rustup_override_dir(cwd, settings));
    let file = cwd
        .ancestors()
        .last()
        .and_then(|root| find_toolchain_file(cwd, root));
    let Some((file, project_dir)) = file
        .as_deref()
        .and_then(|file| Some((file, file.parent()?)))
    else {
        return if override_dir.is_some() {
            RustSelection::Rustup
        } else {
            RustSelection::Unpinned
        };
    };
    if override_dir.is_some_and(|override_dir| override_dir.starts_with(project_dir)) {
        return RustSelection::Rustup;
    }
    managed_candidate(file, project_dir.to_path_buf())
        .map(RustSelection::Managed)
        .unwrap_or(RustSelection::Rustup)
}

fn managed_candidate(file: &Path, project_dir: PathBuf) -> Option<Candidate> {
    let bytes = std::fs::read(file).ok()?;
    let request = pnpm_rust_toolchain::read_toolchain_file(file).ok()?.ok()?;
    Some(Candidate::RustToolchain { project_dir, request, identity: create_hex_hash_bytes(&bytes) })
}

/// The nearest directory at or above `cwd` that rustup's `settings` file
/// records an override for.
fn rustup_override_dir(cwd: &Path, settings: &Path) -> Option<PathBuf> {
    let settings: toml::Table = std::fs::read_to_string(settings)
        .ok()?
        .parse()
        .ok()?;
    let overrides = settings.get("overrides")?.as_table()?;
    cwd.ancestors()
        .find(|dir| {
            dir.to_str()
                .is_some_and(|dir| overrides.contains_key(dir))
        })
        .map(Path::to_path_buf)
}

/// A toolchain an invocation names the rustup way. It outranks a toolchain
/// file, as it does for rustup.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ToolchainOverride {
    /// `RUSTUP_TOOLCHAIN` is the directory of a toolchain.
    Dir(PathBuf),
    /// A release channel, and how many leading arguments named it.
    Release { channel: Channel, selector_args: usize },
    /// A name only rustup resolves, such as a linked toolchain.
    Rustup,
}

/// The override in a `+<toolchain>` first argument, or else in
/// `rustup_toolchain`, the value of `RUSTUP_TOOLCHAIN`.
pub(super) fn toolchain_override(
    args: &[OsString],
    rustup_toolchain: Option<&OsStr>,
) -> Option<ToolchainOverride> {
    let plus_toolchain = args
        .first()
        .and_then(|arg| arg.to_str())
        .and_then(|arg| arg.strip_prefix('+'));
    if let Some(name) = plus_toolchain {
        return Some(release_override(name, 1));
    }
    let value = rustup_toolchain.filter(|value| !value.is_empty())?;
    if Path::new(value).is_absolute() {
        return Some(ToolchainOverride::Dir(PathBuf::from(value)));
    }
    Some(value.to_str().map_or(ToolchainOverride::Rustup, |name| release_override(name, 0)))
}

fn release_override(name: &str, selector_args: usize) -> ToolchainOverride {
    match parse_toolchain_name(name) {
        Some(channel) => ToolchainOverride::Release { channel, selector_args },
        None => ToolchainOverride::Rustup,
    }
}

/// Run the tool of the toolchain `selection` names.
///
/// A release goes to a rustup proxy when one is next on `PATH`, so a
/// machine with rustup keeps one copy of the toolchains it selects this
/// way. Without rustup, pnpm installs the release.
pub(super) fn run_toolchain_override(
    shim: &ShimInvocation<'_>,
    selection: ToolchainOverride,
    args: &[OsString],
    state_dir: &Path,
) -> i32 {
    match selection {
        ToolchainOverride::Dir(dir) => {
            let toolchain = InstalledToolchain { dir };
            let program = toolchain.executable(shim.name);
            // A directory whose `bin` holds the shims would run this
            // dispatcher again.
            if !program.is_file() || is_this_shim(&program) {
                return run_next_on_path(shim, args);
            }
            exec_program_with_bin_dirs(&program, &[toolchain.bin_dir()], args)
        }
        ToolchainOverride::Release { channel, selector_args } => {
            let next = next_program(shim);
            if next.as_deref().is_some_and(is_rustup_proxy) {
                return run_program_on_path(shim, next, args);
            }
            let request = std::env::current_dir()
                .map_err(miette::Report::msg)
                .and_then(|cwd| {
                    ToolchainRequest::for_channel_in(channel.clone(), &cwd)
                        .map_err(miette::Report::new)
                });
            match request {
                Ok(request) => {
                    run_rust_toolchain(shim, state_dir, &request, shim.name, &args[selector_args..])
                }
                Err(error) => {
                    pnpm_diagnostics::eprintln!(
                        "pnpm: failed to prepare Rust {channel}: {error:?}",
                    );
                    1
                }
            }
        }
        ToolchainOverride::Rustup => run_next_on_path(shim, args),
    }
}

/// Whether `program` is one of rustup's proxies: they sit beside `rustup`.
/// A proxy is not always a link to `rustup`. Homebrew installs each one as
/// a wrapper script.
fn is_rustup_proxy(program: &Path) -> bool {
    program
        .parent()
        .is_some_and(|dir| which::which_in("rustup", Some(dir), dir).is_ok())
}

/// rustup, where the machine has it: on `PATH`, or in Cargo's home, where
/// Cargo finds the proxies whatever `PATH` holds.
pub(super) fn installed_rustup(shim: &ShimInvocation<'_>) -> Option<PathBuf> {
    let on_path = next_program(&ShimInvocation { name: RUSTUP, ..*shim });
    on_path.or_else(|| {
        let cargo_home = std::env::var_os("CARGO_HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .or_else(|| pnpm_config::home_dir().map(|home| home.join(".cargo")))?;
        let rustup = cargo_home
            .join("bin")
            .join(format!("{RUSTUP}{}", std::env::consts::EXE_SUFFIX));
        (rustup.is_file() && !is_this_shim(&rustup)).then_some(rustup)
    })
}

/// Whether the shims stand in for rustup: the machine has none, and the
/// [`RUSTUP`] shim is beside this one. With it there, Cargo takes the
/// shims for rustup's proxies and runs `rustc` from
/// `$RUSTUP_HOME/toolchains/$RUSTUP_TOOLCHAIN` itself. Without it, every
/// `rustc` Cargo runs would come back through a shim.
fn stands_in_for_rustup(shim: &ShimInvocation<'_>) -> bool {
    super::native_shim_is_installed(shim.bin_dir, RUSTUP) && installed_rustup(shim).is_none()
}

/// Install the toolchain `request` names, if it is not in the store yet,
/// and run its `tool` the way the [module](self) describes.
pub(super) fn run_rust_toolchain(
    shim: &ShimInvocation<'_>,
    state_dir: &Path,
    request: &ToolchainRequest,
    tool: &str,
    args: &[OsString],
) -> i32 {
    let (toolchain, named) = match prepare_for_shim(shim, state_dir, request) {
        Ok(prepared) => prepared,
        Err(error) => {
            pnpm_diagnostics::eprintln!(
                "pnpm: failed to prepare Rust {}: {error:?}",
                request.channel,
            );
            return 1;
        }
    };
    let program = toolchain.executable(tool);
    if !program.is_file() {
        pnpm_diagnostics::eprintln!(
            "pnpm: Rust {} as installed has no {tool}. List the component that provides it under `components` in rust-toolchain.toml.",
            request.channel,
        );
        return 127;
    }
    match named {
        Some(named) => exec_program_with_env(
            &program,
            &[shim.bin_dir.to_path_buf(), toolchain.bin_dir()],
            &[
                ("RUSTUP_HOME", named.rustup_home.as_os_str()),
                ("RUSTUP_TOOLCHAIN", OsStr::new(&named.name)),
            ],
            args,
        ),
        // Cargo finds `cargo-clippy` and the other subcommands in
        // `$CARGO_HOME/bin` before `PATH`.
        None => exec_program_with_env(
            &program,
            &[toolchain.bin_dir()],
            &[("RUSTUP_TOOLCHAIN", toolchain.dir.as_os_str())],
            args,
        ),
    }
}

/// The toolchain `request` names, and its rustup name where the shims
/// [stand in for rustup](stands_in_for_rustup).
fn prepare_for_shim(
    shim: &ShimInvocation<'_>,
    state_dir: &Path,
    request: &ToolchainRequest,
) -> miette::Result<(InstalledToolchain, Option<NamedToolchain>)> {
    if stands_in_for_rustup(shim) {
        let named = prepare_named_toolchain(state_dir, request)?;
        Ok((named.toolchain.clone(), Some(named)))
    } else {
        Ok((prepare_toolchain(state_dir, request)?, None))
    }
}

/// [`prepare_toolchain`], under the name rustup gives the toolchain, with
/// everything that name already holds.
pub(super) fn prepare_named_toolchain(
    state_dir: &Path,
    request: &ToolchainRequest,
) -> miette::Result<NamedToolchain> {
    let config = trusted_rust_config(state_dir)?;
    if let Some(named) = named_toolchain(&config, request) {
        return Ok(named);
    }
    let lock = lock_toolchain_name(&config, &request.channel).map_err(miette::Report::new)?;
    let request = accumulated_request(&config, request, &lock);
    let toolchain = prepare_toolchain(state_dir, &request)?;
    name_toolchain(&config, &request, toolchain, &lock).map_err(miette::Report::new)
}

/// The toolchain `request` names, installed if it is not in the store yet.
/// One that is runs without the async runtime and the HTTP client an
/// install needs: editors run these tools over and over.
fn prepare_toolchain(
    state_dir: &Path,
    request: &ToolchainRequest,
) -> miette::Result<InstalledToolchain> {
    let config = trusted_rust_config(state_dir)?;
    if let Some(toolchain) = installed_toolchain(&config, request) {
        return Ok(toolchain);
    }
    crate::block_on_runtime("pacquet-global-shim-rust", async move {
        let client = crate::State::new_http_client(&config).map_err(miette::Report::new)?;
        install_toolchain::<StderrReporter>(&config, &client, request).await
            .map_err(miette::Report::new)
    })
}

/// Run the next `name` on `PATH` after the shim's own directory, for a
/// project whose toolchain pnpm does not manage, or a shim that is switched
/// off.
pub(super) fn run_next_on_path(shim: &ShimInvocation<'_>, args: &[OsString]) -> i32 {
    run_program_on_path(shim, next_program(shim), args)
}

/// Run `program`, what [`next_program`] found for `shim`.
fn run_program_on_path(
    shim: &ShimInvocation<'_>,
    program: Option<PathBuf>,
    args: &[OsString],
) -> i32 {
    let Some(program) = program else {
        pnpm_diagnostics::eprintln!(
            "ERR_PNPM_SHIM_NO_TARGET  No rust-toolchain.toml names a toolchain for {} here, and no other {} is on PATH.",
            shim.name,
            shim.name,
        );
        return 127;
    };
    exec_program_with_bin_dirs(&program, &[], args)
}

fn is_this_shim(program: &Path) -> bool {
    pnpm_executor::current_executable()
        .is_ok_and(|shim| same_file::is_same_file(program, shim).unwrap_or(false))
}

fn next_program(shim: &ShimInvocation<'_>) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let executable = pnpm_executor::current_executable().unwrap_or_default();
    next_on_path(shim.name, shim.bin_dir, &executable, &path)
}

/// The first `name` on `path` that is not a shim: outside `bin_dir`, which
/// holds the shim itself, and not a link back to `shim` from elsewhere,
/// which would run this dispatcher again. Only absolute entries are
/// searched, so a relative one cannot resolve against the project the shim
/// runs in.
fn next_on_path(name: &str, bin_dir: &Path, shim: &Path, path: &OsStr) -> Option<PathBuf> {
    let shim_dir = dunce::canonicalize(bin_dir).ok();
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .filter(|dir| dunce::canonicalize(dir).ok() != shim_dir)
        .filter_map(|dir| which::which_in(name, Some(&dir), &dir).ok())
        .find(|program| !same_file::is_same_file(program, shim).unwrap_or(false))
}

fn trusted_rust_config(state_dir: &Path) -> miette::Result<Config> {
    if state_dir.as_os_str().is_empty() {
        return Err(miette::miette!("the pnpm state directory could not be resolved"));
    }
    super::trusted_runtime_config(&state_dir.join(RUST_ENVS_DIR_NAME))
}

/// Reports what a toolchain install says on stderr, where it does not mix
/// with the output of the tool the shim runs.
struct StderrReporter;

impl Reporter for StderrReporter {
    fn emit(event: &LogEvent) {
        if let LogEvent::Global(log) = event {
            pnpm_diagnostics::eprintln!("pnpm: {}", log.message);
        }
    }
}

#[cfg(test)]
mod tests;
