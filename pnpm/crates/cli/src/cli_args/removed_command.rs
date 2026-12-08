//! Commands pnpm no longer has. Without this check, a removed command
//! falls through to running a script or binary of the same name, and
//! `pnpm env` would run the system `env`, which prints the environment.

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;

/// A removed command, named by the first argument of a command line that
/// matched no other command.
#[derive(Debug, Display, Error, Diagnostic)]
#[non_exhaustive]
pub enum RemovedCommandError {
    #[display(r#""pnpm env" was removed"#)]
    #[diagnostic(
        code(ERR_PNPM_ENV_REMOVED),
        help(
            r#"Use "pnpm runtime set node <version> -g" to install Node.js, "pnpm runtime unset node -g" to remove every installed version, and "pnpm view node versions" to list its versions."#
        )
    )]
    Env,
}

/// Fail when `command` starts with the name of a removed command.
pub fn reject_removed_command(command: &[String]) -> Result<(), RemovedCommandError> {
    match command.first().map(String::as_str) {
        Some("env") => Err(RemovedCommandError::Env),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
