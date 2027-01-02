//! Handling of a global bin directory that is not on `PATH`.

use super::{
    bootstrap,
    warn_global,
};
use pnpm_config::{
    CheckGlobalBinDirError,
    check_global_bin_dir,
};
use pnpm_reporter::Reporter;
use std::{
    fs,
    path::Path,
};

/// How a global command treats a global bin directory that is not on `PATH`.
#[derive(Debug, Clone, Copy)]
pub(crate) enum OffPathBinDir {
    /// Refuse with `ERR_PNPM_GLOBAL_BIN_DIR_NOT_IN_PATH`.
    Refuse,
    /// Continue without an off-path check.
    Allow,
}

/// Validate the global bin dir is on `PATH` and writable, required for
/// mutating commands. The directory is created first, so a fresh
/// `PNPM_HOME` whose `bin` is already on `PATH` but not yet on disk
/// works on the first global command.
///
/// `pnpm add -g` and `pnpm install -g` pass [`OffPathBinDir::Allow`]: the
/// package is installed and linked in the bin directory even when that
/// directory is not on `PATH` yet. Failing there would make the first global
/// install impossible for users whose shell was not yet configured.
pub(crate) fn check_bin_dir<Reporter: self::Reporter>(
    global_bin_dir: &Path,
    off_path: OffPathBinDir,
    pnpm_home_dir: Option<&Path>,
) -> miette::Result<()> {
    fs::create_dir_all(global_bin_dir)
        .map_err(|error| {
            let bin_dir = global_bin_dir.display();
            miette::miette!("failed to create the global bin directory {bin_dir}: {error}")
        })?;
    let path_env = std::env::var("PATH").ok();
    match off_path {
        OffPathBinDir::Refuse => require_on_path(global_bin_dir, path_env.as_deref()),
        OffPathBinDir::Allow => {
            allow_off_path::<Reporter>(global_bin_dir, path_env.as_deref(), pnpm_home_dir)
        }
    }
}

fn require_on_path(global_bin_dir: &Path, path_env: Option<&str>) -> miette::Result<()> {
    check_global_bin_dir(global_bin_dir, path_env, true).map_err(miette::Report::new)
}

pub(crate) fn allow_off_path<Reporter: self::Reporter>(
    global_bin_dir: &Path,
    path_env: Option<&str>,
    pnpm_home_dir: Option<&Path>,
) -> miette::Result<()> {
    match check_global_bin_dir(global_bin_dir, path_env, true) {
        Ok(()) => Ok(()),
        Err(CheckGlobalBinDirError::NotInPath {
            global_bin_dir: configured_bin_dir,
            hint,
        }) => {
            handle_off_path::<Reporter>(&configured_bin_dir, &hint, pnpm_home_dir);
            Ok(())
        }
        Err(CheckGlobalBinDirError::NoPathEnv) => {
            let hint =
                "The PATH environment variable is not set. Set PATH and add the directory to it.";
            handle_off_path::<Reporter>(global_bin_dir, hint, pnpm_home_dir);
            Ok(())
        }
        Err(error @ CheckGlobalBinDirError::NotWritable { .. }) => Err(miette::Report::new(error)),
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum AutoSetup {
    Disabled,
    Enabled,
}

fn handle_off_path<Reporter: self::Reporter>(
    global_bin_dir: &Path,
    hint: &str,
    pnpm_home_dir: Option<&Path>,
) {
    let auto_setup =
        if bootstrap::auto_setup_enabled() { AutoSetup::Enabled } else { AutoSetup::Disabled };
    handle_off_path_with::<Reporter>(
        global_bin_dir,
        hint,
        pnpm_home_dir,
        auto_setup,
        bootstrap::setup_global_pnpm,
    );
}

pub(crate) fn handle_off_path_with<Reporter: self::Reporter>(
    global_bin_dir: &Path,
    hint: &str,
    pnpm_home_dir: Option<&Path>,
    auto_setup: AutoSetup,
    setup_global_pnpm: impl FnOnce(Option<&Path>, &Path) -> Result<(), String>,
) {
    warn_off_path_global_bin::<Reporter>(global_bin_dir, hint, auto_setup);
    match auto_setup {
        AutoSetup::Disabled => return,
        AutoSetup::Enabled => {}
    }
    if let Err(error) = setup_global_pnpm(pnpm_home_dir, global_bin_dir) {
        warn_global::<Reporter>(error);
    }
}

fn warn_off_path_global_bin<Reporter: self::Reporter>(
    global_bin_dir: &Path,
    hint: &str,
    auto_setup: AutoSetup,
) {
    let auto_setup_advice = match auto_setup {
        AutoSetup::Disabled => " Set PNPM_AUTO_SETUP=1 to let pnpm run setup automatically.",
        AutoSetup::Enabled => "",
    };
    let message = format!(
        r#"The configured global bin directory "{}" is not in PATH. Add it to PATH. {hint}{auto_setup_advice}"#,
        global_bin_dir.display(),
    );
    warn_global::<Reporter>(message);
}
