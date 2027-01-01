//! Extensions to clap's built-in help command.

mod report;

use crate::flag_relocation::{
    ArgTable,
    find_positional,
    relocate_pre_subcommand_flags,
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
    let Some(index) = help_index(&command, &argv) else {
        return Some((command, argv));
    };
    let argv: Vec<_> = argv
        .into_iter()
        .enumerate()
        .filter(|(position, token)| *position <= index || !spells_all_flag(token))
        .map(|(_, token)| token)
        .collect();
    if !argv
        .iter()
        .take_while(|arg| *arg != "--")
        .any(|arg| arg == "--json")
    {
        return Some((command, argv));
    }
    print_json(command, argv);
    None
}

fn help_index(cmd: &Command, argv: &[OsString]) -> Option<usize> {
    if !argv.iter().any(|arg| arg == "help") {
        return None;
    }
    let top_level = ArgTable::top_level(cmd);
    let subcommand_union = ArgTable::subcommand_union(cmd);
    find_positional(argv, 1, &top_level, &subcommand_union).filter(|&index| argv[index] == "help")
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
    let argv = relocate_pre_subcommand_flags(&root, argv);
    root.build();
    let matches = root.try_get_matches_from_mut(argv).unwrap_or_else(|error| error.exit());
    let help = matches.subcommand_matches("help").expect("parsed a help request");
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
