//! The host-wide locks an engine install takes: one around the
//! env lockfile an engine is recorded in, and one around each engine's slot.

use crate::{
    cli_args::pre_command::warn_unfiltered,
    slot_lock,
};
use miette::{
    Context,
    IntoDiagnostic,
};
use pnpm_config::Config;
use pnpm_crypto_hash::create_short_hash;
use pnpm_fs::DirLock;
use pnpm_lockfile::Lockfile;
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    Reporter,
};
use std::{
    path::{
        Path,
        PathBuf,
    },
    time::Duration,
};

/// Take the host-wide lock guarding this engine's slot, or `None` when
/// another process holds it: the engine is then installed privately. A
/// lock that cannot be established at all is reported and treated the
/// same, since the private install needs none.
pub(super) fn engine_install_lock<Reporter: self::Reporter>(
    config: &Config,
    package_name: &str,
    version: &str,
) -> Option<DirLock> {
    let name = format!("{}@{version}.lock", package_name.replace('/', "+"));
    let path = config.store_dir
        .tmp()
        .join("engine-locks")
        .join(name);
    match slot_lock::acquire(path.clone()) {
        Ok(lock) => lock,
        Err(error) => {
            Reporter::emit(&LogEvent::Pnpm(PnpmLog {
                level: LogLevel::Warn,
                message: format!(
                    "Could not lock the package manager engine install at {}: {error}. Installing it into a private directory instead.",
                    path.display(),
                ),
                prefix: String::new(),
            }));
            None
        }
    }
}

/// Take the host-wide lock guarding the env lockfile in `env_root`. `None`
/// when it cannot be taken: the caller then writes the file unserialized.
pub(super) async fn package_manager_env_lock<Reporter: self::Reporter>(
    config: &Config,
    env_root: &Path,
) -> miette::Result<Option<DirLock>> {
    let path = package_manager_env_lock_path(config, env_root);
    tokio::task::spawn_blocking(move || acquire_env_lock::<Reporter>(&path))
        .await
        .into_diagnostic()
        .wrap_err("wait for the package-manager environment lock")
}

/// [`package_manager_env_lock`] without a wait: `None` when another process
/// holds the lock.
pub(super) fn try_package_manager_env_lock(config: &Config, env_root: &Path) -> Option<DirLock> {
    let path = package_manager_env_lock_path(config, env_root);
    DirLock::acquire(path, Duration::ZERO, ABANDONED_AFTER).ok().flatten()
}

/// Every `env_root` whose env lockfile resolves to the same file shares the
/// lock: a project's lockfile may be a symbolic link that is written through.
pub(super) fn package_manager_env_lock_path(config: &Config, env_root: &Path) -> PathBuf {
    let normalized = pnpm_fs::lexical_normalize(&env_root.join(Lockfile::FILE_NAME));
    let resolved = pnpm_fs::realpath_missing(&normalized).unwrap_or(normalized);
    let id = create_short_hash(&resolved.to_string_lossy());
    config.store_dir
        .tmp()
        .join("engine-locks")
        .join(format!("package-manager-env-{id}.lock"))
}

/// Long enough to resolve the engine over a slow link, short enough that a
/// wedged host isn't hung on indefinitely.
const WAIT: Duration = Duration::from_mins(5);

/// Comfortably above [`WAIT`], so a process still legitimately resolving
/// never has its lock stolen by one that gave up waiting.
const ABANDONED_AFTER: Duration = Duration::from_mins(30);

fn acquire_env_lock<Reporter: self::Reporter>(path: &Path) -> Option<DirLock> {
    let warn_about_wait = || {
        warn_unfiltered("Waiting for another pnpm process to look up the package manager version");
    };
    let acquired = pnpm_fs::announce_lock_wait(WAIT, warn_about_wait, |wait| {
        DirLock::acquire(path.to_path_buf(), wait, ABANDONED_AFTER)
    });
    match acquired {
        Ok(Some(lock)) => return Some(lock),
        Ok(None) => warn_unfiltered(
            "Timed out waiting for another pnpm process to look up the package manager version. Continuing without waiting.",
        ),
        // Through the reporter rather than `tracing`, which is only wired to
        // a subscriber when `TRACE` is set and would drop this on every
        // ordinary run.
        Err(error) => Reporter::emit(&LogEvent::Pnpm(PnpmLog {
            level: LogLevel::Warn,
            message: format!(
                "Could not lock the package-manager environment at {}: {error}. Installing without it, which is unsafe if another pnpm is installing concurrently.",
                path.display(),
            ),
            prefix: String::new(),
        })),
    }
    None
}
