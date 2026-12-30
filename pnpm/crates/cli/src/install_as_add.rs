//! `pnpm install <pkg>` as a spelling of `pnpm add <pkg>`.
use crate::{
    option_arity::{
        ArgTable,
        has_package,
    },
    parse_boundary::{
        command_index,
        global_arity,
    },
};
use clap::Command;
use std::ffi::OsString;

/// Rewrite the `install` subcommand token to `add` when a package name
/// follows it. A no-op for every other command line, `pnpm install` with
/// options but no package included.
pub(crate) fn rewrite(cmd: &Command, mut argv: Vec<OsString>) -> Vec<OsString> {
    let Some(subcommand_index) = command_index(&argv) else {
        return argv;
    };
    let Some(install) = cmd
        .find_subcommand(&argv[subcommand_index])
        .filter(|subcommand| subcommand.get_name() == "install")
    else {
        return argv;
    };
    let add = cmd.find_subcommand("add").expect("`add` is a subcommand");
    let package_options = ArgTable::from_subcommands([install, add]);
    if !has_package(&argv[subcommand_index + 1..], global_arity(), &package_options) {
        return argv;
    }
    argv[subcommand_index] = OsString::from("add");
    argv
}

#[cfg(test)]
mod tests;
