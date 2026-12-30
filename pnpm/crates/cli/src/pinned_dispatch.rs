//! Handing the command line to the pnpm a project pins.
//!
//! A handover does not return: this process becomes the pinned pnpm, or
//! waits for it and ends the way it ended. Each function here returns only
//! when this pnpm is to run the command itself.

use super::{
    block_on_runtime,
    cli_args,
    config_overrides::ConfigOverrides,
};
use std::ffi::OsString;

/// Hand `--version` to the pinned pnpm.
///
/// Unlike the other pre-command checks, a pinned pnpm this process cannot
/// install only warns. Printing a version has to work under a read-only
/// home, where installing it and recording the pin have nowhere to write.
pub(super) fn hand_version_flag_to_pinned_pnpm(
    argv: &[OsString],
    child_argv: &[OsString],
    config_overrides: &mut ConfigOverrides,
) -> miette::Result<()> {
    let Some(plan) =
        cli_args::pre_command::pre_command_plan_for_version_flag(argv, config_overrides)?
    else {
        return Ok(());
    };
    block_on_runtime("pacquet-pre-command", cli_args::pre_command::execute_plan(plan, child_argv))
        .or_else(|error| {
            cli_args::pre_command::warn_pinned_pnpm_unusable(&error);
            Ok(())
        })
}

/// Hand the command to the pnpm the project pins, or record the pin and
/// keep the config that loaded along the way in `preloaded_config`.
pub(super) fn hand_over_to_pinned_pnpm(
    invocation: &cli_args::pre_command::Invocation,
    config_overrides: &ConfigOverrides,
    child_argv: &[OsString],
    preloaded_config: &mut Option<Result<pnpm_config::Config, pnpm_config::ConfigLoadFailure>>,
) -> miette::Result<()> {
    let outcome = cli_args::pre_command::pre_command_plan(invocation, config_overrides)?;
    *preloaded_config = outcome.preloaded_config;
    let Some(plan) = outcome.plan else {
        return Ok(());
    };
    let config = block_on_runtime(
        "pacquet-pre-command",
        cli_args::pre_command::execute_plan_reusing_config(plan, child_argv),
    )?;
    if let Some(config) = config {
        *preloaded_config = Some(Ok(config));
    }
    Ok(())
}

/// Hand a command line this pnpm rejected to the pnpm the project pins. A
/// newer or older pnpm may accept an option this one does not know.
pub(super) fn hand_unparsed_to_pinned_pnpm(
    argv: &[OsString],
    child_argv: &[OsString],
    config_overrides: &mut ConfigOverrides,
) -> miette::Result<()> {
    let Some(plan) = cli_args::pre_command::switch_plan_for_unparsed_argv(argv, config_overrides)?
    else {
        return Ok(());
    };
    block_on_runtime("pacquet-pre-command", cli_args::pre_command::execute_plan(plan, child_argv))
}
