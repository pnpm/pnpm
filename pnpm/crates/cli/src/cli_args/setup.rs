//! `pnpm setup`: make pnpm available for global use.
//!
//! The CLI is installed into the global packages directory, which links
//! `pnpm`, `pn`, `pnpx`, and `pnx` into `$PNPM_HOME/bin` as native shims,
//! and `PNPM_HOME` plus `$PNPM_HOME/bin` are added to the user's environment
//! (the shell rc file on POSIX, the registry on Windows), unless
//! `--no-modify-path` is passed.

mod gh_actions_env;
mod path_extender;

use super::shadowing_pnpm::{
    SetupPathEntry,
    warn_if_shadowed_after_setup,
};
use crate::process::Command;
use clap::Args;
use miette::{
    Context,
    IntoDiagnostic,
};
use path_extender::{
    AddDirToEnvPathOpts,
    AddingPosition,
    ConfigFileChangeType,
    ConfigReport,
    PathExtenderError,
    PathExtenderReport,
    sh_quote,
};
use pnpm_cmd_shim::pwsh_quote;
use pnpm_config::{
    Host,
    PNPM_VERSION,
    default_pnpm_home_dir,
    ensure_windows_home_dir_env,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};
use std::{
    fs,
    path::Path,
};

#[derive(Debug, Args)]
pub struct SetupArgs {
    /// Override the `PNPM_HOME` env variable in case it already exists.
    // `help` carries the verbatim pnpm wording (un-backticked) for `--help`,
    // while the doc comment keeps backticks for rustdoc.
    #[clap(
        long,
        short = 'f',
        help = "Override the PNPM_HOME env variable in case it already exists"
    )]
    pub force: bool,

    /// Install pnpm without adding it to `PATH`: leave the shell config file,
    /// the Windows registry, and the GitHub Actions environment files unchanged.
    #[clap(
        long,
        help = "Install pnpm without adding it to PATH: leave the shell config file, the Windows registry, and the GitHub Actions environment files unchanged"
    )]
    pub no_modify_path: bool,
}

impl SetupArgs {
    pub async fn run<Reporter: self::Reporter + 'static>(self, dir: &Path) -> miette::Result<()> {
        let output = handler::<Reporter>(self.force, self.no_modify_path, dir)?;
        pnpm_diagnostics::println!("{output}");
        Ok(())
    }
}

fn handler<Reporter: self::Reporter + 'static>(
    force: bool,
    no_modify_path: bool,
    dir: &Path,
) -> miette::Result<String> {
    if cfg!(target_family = "wasm") {
        return Err(miette::miette!(
            code = "ERR_PNPM_UNSUPPORTED_RUNTIME",
            "pnpm setup requires an installable pnpm distribution. This WebContainer runtime cannot install itself globally."
        ));
    }
    ensure_windows_home_dir_env::<Host>()?;
    let pnpm_home_dir = default_pnpm_home_dir::<Host>().ok_or_else(|| {
        miette::miette!(
            "Could not determine the pnpm home directory. Set the PNPM_HOME environment variable."
        )
    })?;
    // Validate before any side effect: an unsafe `PNPM_HOME` must not reach
    // the self-install subprocess's `PATH`.
    path_extender::validate_pnpm_home_dir(&pnpm_home_dir)?;
    let bin_dir = pnpm_home_dir.join("bin");
    if !no_modify_path {
        gh_actions_env::validate_gh_actions_env_file_values::<Host>(&pnpm_home_dir, &bin_dir)?;
    }

    let exec_path = pnpm_executor::current_executable()
        .into_diagnostic()
        .wrap_err("determine the path to the pnpm executable")?;
    // pacquet is always a native executable (never a `.js` entrypoint), so
    // pnpm's single-executable branch always applies: install the CLI
    // globally and write the alias scripts.
    install_cli_globally::<Reporter>(&resolve_executable(&exec_path)?, &pnpm_home_dir, dir)?;

    let (output, path_entry) = if no_modify_path {
        let shell = ManualSetupShell::current();
        (render_unmodified_path_output(&pnpm_home_dir, &shell), SetupPathEntry::LeftAlone)
    } else {
        add_pnpm_home_to_env::<Reporter>(force, &pnpm_home_dir, &bin_dir, dir)?
    };
    remove_legacy_homedir_shims(&pnpm_home_dir);
    warn_if_shadowed_after_setup::<Reporter>(&bin_dir, &path_entry, &dir.to_string_lossy());
    Ok(output)
}

/// How `PNPM_HOME` and its `bin` directory are added to the user's environment.
fn env_path_opts(force: bool) -> AddDirToEnvPathOpts<'static> {
    AddDirToEnvPathOpts {
        config_section_name: "pnpm",
        proxy_var_name: Some("PNPM_HOME"),
        proxy_var_sub_dir: Some("bin"),
        overwrite: force,
        position: AddingPosition::Start,
    }
}

/// Add `PNPM_HOME` and its `bin` directory to the user's environment and, on
/// GitHub Actions, to the rest of the job. A setup that falls back to manual
/// instructions leaves `PATH` alone.
fn add_pnpm_home_to_env<Reporter: self::Reporter + 'static>(
    force: bool,
    pnpm_home_dir: &Path,
    bin_dir: &Path,
    dir: &Path,
) -> miette::Result<(String, SetupPathEntry)> {
    let env_path_result = path_extender::add_dir_to_env_path(pnpm_home_dir, &env_path_opts(force));
    let path_entry =
        SetupPathEntry::after_env_update(&env_path_result, path_extender::persisted_path_dirs);
    let output = render_env_path_outcome(env_path_result, pnpm_home_dir)?;
    gh_actions_env::write_gh_actions_env_files::<Reporter, Host>(dir, pnpm_home_dir, bin_dir);
    Ok((output, path_entry))
}

/// The output of a setup whose CLI install succeeded.
///
/// Unavailable shell configuration or registry access leaves pnpm installed,
/// with instructions for configuring the environment manually.
fn render_env_path_outcome(
    result: Result<PathExtenderReport, PathExtenderError>,
    pnpm_home_dir: &Path,
) -> miette::Result<String> {
    match result {
        Ok(report) => Ok(render_setup_output(&report)),
        Err(
            error @ (PathExtenderError::UnknownShell | PathExtenderError::NoShellConfig { .. }),
        ) => Ok(render_manual_setup_output(&error, pnpm_home_dir)),
        Err(error @ (PathExtenderError::RegRead | PathExtenderError::FailedSetEnv { .. })) => {
            Ok(render_windows_manual_setup_output(&error, pnpm_home_dir))
        }
        Err(error) => Err(error.into()),
    }
}

fn render_windows_manual_setup_output(reason: &PathExtenderError, pnpm_home_dir: &Path) -> String {
    format!(
        "{reason}\n\npnpm is installed, but its environment could not be saved in the registry.\nTo start using pnpm in this PowerShell session, run:\n{}\n\nAdd these lines to your PowerShell profile to use pnpm in future sessions.",
        powershell_env_lines(pnpm_home_dir),
    )
}

fn render_manual_setup_output(reason: &PathExtenderError, pnpm_home_dir: &Path) -> String {
    format!(
        "{reason} No shell config file was changed.\n\nTo start using pnpm, add these lines to your shell config file:\n{}",
        posix_env_lines(pnpm_home_dir),
    )
}

/// The shell whose syntax `pnpm setup --no-modify-path` prints the settings in.
#[derive(Debug)]
enum ManualSetupShell {
    PowerShell,
    /// The POSIX shell [`path_extender::detect_current_shell`] found, if any.
    Posix(Option<String>),
}

impl ManualSetupShell {
    fn current() -> Self {
        if cfg!(windows) {
            ManualSetupShell::PowerShell
        } else {
            ManualSetupShell::Posix(path_extender::detect_current_shell())
        }
    }
}

/// The output of `pnpm setup --no-modify-path`: the block setup would have
/// written for `shell`, or `export` lines for a shell it does not write to.
fn render_unmodified_path_output(pnpm_home_dir: &Path, shell: &ManualSetupShell) -> String {
    match shell {
        ManualSetupShell::PowerShell => format!(
            "pnpm is installed. The environment was left unchanged.\nTo start using pnpm in this PowerShell session, run:\n{}\n\nAdd these lines to your PowerShell profile to use pnpm in future sessions.",
            powershell_env_lines(pnpm_home_dir),
        ),
        ManualSetupShell::Posix(shell) => {
            let settings = shell
                .as_deref()
                .and_then(|shell| {
                    path_extender::render_shell_settings(
                        shell,
                        pnpm_home_dir,
                        &env_path_opts(false),
                    )
                })
                .unwrap_or_else(|| posix_env_lines(pnpm_home_dir));
            format!(
                "pnpm is installed. No shell config file was changed.\n\nTo start using pnpm, add these lines to your shell config file:\n{settings}",
            )
        }
    }
}

fn posix_env_lines(pnpm_home_dir: &Path) -> String {
    format!(
        "export PNPM_HOME={}\nexport PATH=\"$PNPM_HOME/bin:$PATH\"",
        sh_quote(&pnpm_home_dir.to_string_lossy()),
    )
}

fn powershell_env_lines(pnpm_home_dir: &Path) -> String {
    format!(
        "$env:PNPM_HOME = {}\n$env:Path = \"$env:PNPM_HOME\\bin;$env:Path\"",
        pwsh_quote(&pnpm_home_dir.to_string_lossy()),
    )
}

/// Install the CLI as a global package using `pnpm add -g file:<dir>`,
/// placing it in the standard global directory alongside other globally
/// installed packages.
fn install_cli_globally<Reporter: self::Reporter + 'static>(
    exec_path: &Path,
    pnpm_home_dir: &Path,
    prefix_dir: &Path,
) -> miette::Result<()> {
    let exec_dir = exec_path
        .parent()
        .ok_or_else(|| miette::miette!("the pnpm executable has no parent directory"))?;
    let exec_name = exec_path
        .file_name()
        .ok_or_else(|| miette::miette!("the pnpm executable has no file name"))?
        .to_string_lossy()
        .into_owned();
    let pkg_json_path = exec_dir.join("package.json");

    // Write a package.json if one doesn't already exist. (Updated tarballs
    // ship with package.json already.)
    let created_pkg_json = !pkg_json_path.exists();
    if created_pkg_json {
        fs::write(&pkg_json_path, standalone_manifest(&exec_name).to_string())
            .into_diagnostic()
            .wrap_err("write the temporary package.json next to the pnpm executable")?;
    }

    info::<Reporter>(
        prefix_dir.to_string_lossy().into_owned(),
        format!("Installing pnpm CLI globally from {}", exec_dir.display()),
    );

    // The published `pnpm` package ships a preinstall/postinstall pair that
    // hardlinks the platform-specific binary out of its optional platform
    // packages. None of that applies here: this `file:` dependency is the
    // standalone executable itself, the platform packages aren't installed
    // alongside it, and the host may have no `node` to run the scripts.
    // Skipping them also avoids a build-approval prompt for pnpm's own
    // install.
    let separator = if cfg!(windows) { ";" } else { ":" };
    // Build `PATH` as an `OsString` so a non-UTF-8 ambient `PATH` is
    // preserved verbatim rather than lost to a lossy string conversion.
    let mut path_value = pnpm_home_dir.join("bin").into_os_string();
    path_value.push(separator);
    if let Some(existing) = std::env::var_os("PATH") {
        path_value.push(existing);
    }
    let status = Command::new(exec_path)
        .args(["add", "-g", "--ignore-scripts", &format!("file:{}", exec_dir.display())])
        .env("PNPM_HOME", pnpm_home_dir)
        .env("PATH", path_value)
        .status();

    // Always attempt the cleanup, but let the install error take precedence
    // over a cleanup error.
    let cleanup = if created_pkg_json { fs::remove_file(&pkg_json_path) } else { Ok(()) };

    let status = status.into_diagnostic().wrap_err("run the global pnpm install")?;
    if !status.success() {
        let code = exit_code_label(status.code());
        return Err(miette::miette!("Failed to install pnpm globally (exit code {code})"));
    }
    cleanup
        .into_diagnostic()
        .wrap_err("remove the temporary package.json next to the pnpm executable")?;
    Ok(())
}

/// On macOS [`std::env::current_exe`] can be a symlink, such as npm's
/// `<prefix>/bin/pnpm`, whose directory is not the pnpm package.
fn resolve_executable(exec_path: &Path) -> miette::Result<std::path::PathBuf> {
    dunce::canonicalize(exec_path)
        .into_diagnostic()
        .wrap_err_with(|| format!("resolve the pnpm executable at {}", exec_path.display()))
}

/// The manifest `pnpm setup` writes next to a standalone executable that ships
/// without one, so the global install has a package to install.
///
/// The package is `pnpm`, the name `pnpm self-update` installs the engine
/// under, and it declares every command pnpm links a shim for, so the
/// global install records them as this package's.
///
/// `type: module` matters even though nothing here is imported as a package:
/// without it Node.js reparses the ESM files shipped alongside the executable
/// as `CommonJS` first and warns on every spawn.
fn standalone_manifest(exec_name: &str) -> serde_json::Value {
    serde_json::json!({
        "name": "pnpm",
        "version": PNPM_VERSION,
        "type": "module",
        "bin": { "pnpm": exec_name, "pn": exec_name, "pnpx": exec_name, "pnx": exec_name },
        "files": [exec_name, "dist/"],
    })
}

fn exit_code_label(code: Option<i32>) -> String {
    code.map(|code| code.to_string()).unwrap_or_else(|| "unknown".to_string())
}

/// v10-layout shim names that v11 writes under `pnpm_home_dir/bin` instead.
const LEGACY_HOME_DIR_SHIM_NAMES: &[&str] = &[
    "pnpm", "pnpm.cmd", "pnpm.ps1", "pn", "pn.cmd", "pn.ps1", "pnpx", "pnpx.cmd", "pnpx.ps1",
    "pnx", "pnx.cmd", "pnx.ps1",
];

fn remove_legacy_homedir_shims(pnpm_home_dir: &Path) {
    for name in LEGACY_HOME_DIR_SHIM_NAMES {
        // A leftover shim is harmless once PATH points at bin/, so failure here is fine.
        let _ = fs::remove_file(pnpm_home_dir.join(name));
    }
}

/// Render the user-facing summary of what changed.
fn render_setup_output(report: &PathExtenderReport) -> String {
    let mut output = Vec::new();
    if let Some(config_file) = &report.config_file {
        output.push(report_config_change(config_file));
    }
    if report.old_settings == report.new_settings {
        output.push(
            "No changes to the environment were made. Everything is already up to date.".to_string(
            ),
        );
        return output.join("\n\n");
    }
    output.push(format!("The following configuration changes were made:\n{}", report.new_settings));
    match &report.config_file {
        None => output.push("Setup complete. Open a new terminal to start using pnpm.".to_string()),
        Some(config_file) if config_file.change_type != ConfigFileChangeType::Skipped => {
            output.push(format!("To start using pnpm, run:\n{}\n", config_file.reload_command()));
        }
        Some(_) => {}
    }
    output.join("\n\n")
}

fn report_config_change(config_report: &ConfigReport) -> String {
    let path = config_report.path.display();
    match config_report.change_type {
        ConfigFileChangeType::Created => format!("Created {path}"),
        ConfigFileChangeType::Appended => format!("Appended new lines to {path}"),
        ConfigFileChangeType::Modified => format!("Replaced configuration in {path}"),
        ConfigFileChangeType::Skipped => format!("Configuration already up to date in {path}"),
    }
}

fn info<Reporter: self::Reporter>(prefix: String, message: String) {
    Reporter::emit(&LogEvent::Pnpm(PnpmLog { level: LogLevel::Info, message, prefix }));
}

#[cfg(test)]
mod tests;
