//! JSON help for public commands and arguments.

mod report;

use crate::{
    flag_relocation::relocate_pre_subcommand_flags,
    parse_boundary::help_flags::{
        self,
        Invocation,
    },
};
use clap::{
    Arg,
    ArgAction,
    Command,
};
use std::ffi::OsString;

// Clap's generated help command treats every token as a subcommand name.
// Only the JSON invocation needs an option grammar.
fn help_command() -> Command {
    let path = Arg::new("COMMAND")
        .num_args(0..)
        .help("Command and optional subcommands");
    let all = Arg::new("all")
        .short('a')
        .long("all")
        .alias("no-all")
        .overrides_with("all")
        .action(ArgAction::SetTrue)
        .help("List all available commands");
    Command::new("help")
        .about("Display help for pnpm or a command")
        .disable_help_flag(true)
        .args([path, all, json_option()])
}

// The last JSON flag already selected the output. Both spellings stay in place for value validation.
fn json_option() -> Arg {
    Arg::new("json")
        .long("json")
        .alias("no-json")
        .overrides_with("json")
        .action(ArgAction::SetTrue)
        .help("Print help as JSON")
}

pub(crate) fn prepare(command: Command, argv: Vec<OsString>) -> Option<(Command, Vec<OsString>)> {
    match help_flags::extract(argv) {
        Invocation::Standard(argv) => Some((command, argv)),
        Invocation::TextHelp(argv) => Some((command.arg(json_option().hide(true)), argv)),
        Invocation::JsonHelp(argv) => {
            print_json(command, argv);
            None
        }
    }
}

fn print_json(command: Command, argv: Vec<OsString>) {
    let mut root = command
        .disable_help_subcommand(true)
        .subcommand(help_command());
    let argv = relocate_pre_subcommand_flags(&root, argv);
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
