use crate::{
    option_arity::ArgTable,
    parse_boundary::{
        command_index,
        global_arity,
        option_width,
        passthrough_from,
    },
};
use clap::Command;
use std::ffi::OsString;

pub fn expand_universal_shorthands(cmd: &Command, mut argv: Vec<OsString>) -> Vec<OsString> {
    if !argv
        .iter()
        .any(|token| token == "--silent" || token == "-s")
    {
        return argv;
    }
    let position = command_index(&argv);
    let command = position.and_then(|index| cmd.find_subcommand(&argv[index]));
    let local = command.map(|sub| ArgTable::for_subcommand(cmd, sub));
    let limit = passthrough_from(&argv).unwrap_or(argv.len());
    let mut index = 1;
    while index < limit {
        let Some(token) = argv[index].to_str() else {
            index += 1;
            continue;
        };
        let after_command = position.is_some_and(|pos| index > pos);
        let script = after_command && command.is_none_or(|sub| sub.get_name() == "run");
        let arity = local
            .as_ref()
            .filter(|_| after_command)
            .unwrap_or_else(|| global_arity());
        let width = option_width(token, arity).unwrap_or(1);
        if is_silent(token, script) {
            argv[index] = OsString::from("--reporter=silent");
        }
        index += width;
    }
    argv
}

fn is_silent(token: &str, script: bool) -> bool {
    token == "--silent" || (token == "-s" && !script)
}

#[cfg(test)]
mod tests;
