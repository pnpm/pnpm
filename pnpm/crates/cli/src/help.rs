//! Extensions to clap's built-in help command.

mod report;

use crate::{
    config_overrides::parse_bool,
    parse_boundary::{
        PreCommandPrefixes,
        next_positional_before_separator,
        union_arity,
    },
};
use clap::{
    Arg,
    ArgAction,
    Command,
};
use std::ffi::{
    OsStr,
    OsString,
};

/// Answer JSON help before project dispatch. Leave text help to clap,
/// which already lists all commands without the `--all` flag.
pub(crate) fn prepare(command: Command, argv: Vec<OsString>) -> Option<(Command, Vec<OsString>)> {
    let Some(index) = help_index(&argv, 1) else {
        return Some((command, argv));
    };
    let json = json_enabled(&argv);
    let end = before_separator(&argv).len();
    let argv = argv
        .into_iter()
        .enumerate()
        .filter_map(|(position, token)| {
            if position >= end {
                return Some(token);
            }
            if json_flag(&token).is_some() {
                return None;
            }
            let all = (position > index || json) && spells_all_flag(&token);
            (!all).then_some(token)
        })
        .collect();
    if !json {
        return Some((command, argv));
    }
    print_json(command, argv);
    None
}

pub(crate) fn requests_json(argv: &[OsString]) -> bool {
    json_enabled(argv) && help_index(argv, PreCommandPrefixes::scan(argv).resume_at).is_some()
}

fn before_separator(argv: &[OsString]) -> &[OsString] {
    argv.split(|arg| arg == "--")
        .next()
        .unwrap_or_default()
}

pub(crate) fn json_enabled(argv: &[OsString]) -> bool {
    before_separator(argv)
        .iter()
        .rev()
        .find_map(|arg| json_flag(arg))
        .unwrap_or(false)
}

fn json_flag(token: &OsStr) -> Option<bool> {
    let token = token.to_str()?;
    match token {
        "--json" => Some(true),
        "--no-json" => Some(false),
        _ => {
            let (flag, value) = token.split_once('=')?;
            match flag {
                "--json" => parse_bool(value),
                "--no-json" => parse_bool(value).map(|enabled| !enabled),
                _ => None,
            }
        }
    }
}

fn help_index(argv: &[OsString], from: usize) -> Option<usize> {
    if !argv.iter().any(|arg| arg == "help") {
        return None;
    }
    next_positional_before_separator(argv, from, union_arity())
        .filter(|&index| argv[index] == "help")
}

fn spells_all_flag(token: &OsStr) -> bool {
    token
        .to_str()
        .is_some_and(|token| {
            matches!(token, "--all" | "-a" | "--no-all") || token.starts_with("--all=")
        })
}

// Clap's generated help command treats every token as a subcommand name.
// Only the JSON invocation needs an option grammar.
fn help_command() -> Command {
    let path = Arg::new("COMMAND")
        .num_args(0..)
        .help("Command and optional subcommands");
    let all = Arg::new("all")
        .short('a')
        .long("all")
        .action(ArgAction::SetTrue)
        .help("List all available commands");
    let json = Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Print help as JSON");
    Command::new("help")
        .about("Display help for pnpm or a command")
        .disable_help_flag(true)
        .args([path, all, json])
}

fn print_json(command: Command, argv: Vec<OsString>) {
    let mut root = command
        .disable_help_subcommand(true)
        .subcommand(help_command());
    root.build();
    let matches = root.try_get_matches_from_mut(argv).unwrap_or_else(|error| error.exit());
    let Some(help) = matches.subcommand_matches("help") else {
        root.error(clap::error::ErrorKind::InvalidSubcommand, "expected the help command").exit();
    };
    let words = help
        .get_many::<String>("COMMAND")
        .into_iter()
        .flatten();
    let mut command = &root;
    let mut path = Vec::new();
    for word in words {
        let Some(child) = command
            .find_subcommand(word)
            .filter(|child| !child.is_hide_set())
        else {
            let word = pnpm_text_sanitize::sanitize_inline(word);
            root.error(
                clap::error::ErrorKind::InvalidSubcommand,
                format!("unrecognized subcommand '{word}'"),
            )
            .exit();
        };
        command = child;
        path.push(command.get_name());
    }
    report::print(command, path);
}
