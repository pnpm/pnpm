//! Where pnpm stops parsing argv and starts forwarding it.

use crate::{
    cli_args::grammar,
    option_arity::{
        ArgTable,
        attached_short_option_prefix,
        command_owned::{
            ArgumentSplit,
            split_command_arguments,
        },
        inline_long_option_name,
        leading,
        short_cluster_consumes_value,
    },
};
use clap::Command;
use std::ffi::OsString;

pub(crate) const COMMANDS_TAKING_A_FOREIGN_COMMAND_LINE: [&str; 5] =
    ["run", "exec", "dlx", "create", "set-script"];

pub(crate) const SCRIPT_SHORTCUTS: [&str; 3] = ["test", "start", "stop"];

/// Commands that prefix another command rather than taking arguments of
/// their own, so the command to classify is the positional after them.
const COMMAND_PREFIXES: [&str; 3] = ["recursive", "multi", "m"];

/// The first index of `argv` that must reach the child untouched, or `None`
/// when pnpm owns every token.
///
/// Ways to reach it, all of which pnpm honors:
///
/// - an explicit `--`;
/// - the `pnpm <script>` fallback, where the first positional names no
///   known command;
/// - a command taking a foreign command line, where the boundary is the
///   token after the script or command name it is given.
pub(crate) fn passthrough_from(argv: &[OsString]) -> Option<usize> {
    // Scanned independently of the command: a separator ends parsing even
    // for a command that would otherwise own the rest of argv, as in
    // `pnpm install -- --config.foo=bar`.
    let separator = argv
        .iter()
        .position(|arg| arg == "--")
        .map(|index| index + 1);
    match (separator, command_boundary(argv).map(|boundary| boundary.index)) {
        (Some(separator), Some(command)) => Some(separator.min(command)),
        (separator, command) => separator.or(command),
    }
}

/// `argv` (program name at index 0) split at the invoked command's name,
/// past any `pm`, `with current`, or `recursive` prefix, with the
/// arguments after it split by owner; see [`split_command_arguments`].
pub(crate) struct CommandLineSplit<'a> {
    /// `argv` up to and including the command name.
    head: &'a [OsString],
    arguments: ArgumentSplit,
}

impl<'a> CommandLineSplit<'a> {
    pub(crate) fn of(argv: &'a [OsString]) -> Option<Self> {
        let position = command_index(argv)?;
        let tokens = &argv[position + 1..];
        let command = grammar();
        let arguments =
            match argv[position].to_str().and_then(|name| matching_subcommand(command, name)) {
                Some(subcommand) => split_command_arguments(tokens, global_arity(), subcommand),
                None => ArgumentSplit::trailing(tokens),
            };
        Some(Self { head: &argv[..=position], arguments })
    }

    pub(crate) fn trailing_len(&self) -> usize {
        self.arguments.trailing_len()
    }

    pub(crate) fn command_name(&self) -> &'a OsString {
        self.head.last().expect("the head ends at the command name")
    }

    /// The arguments after the command name, without pnpm's options.
    pub(crate) fn script_arguments(&self) -> Vec<OsString> {
        self.arguments.script_arguments()
    }

    /// `argv` without the arguments that are not pnpm's.
    pub(crate) fn with_pnpm_arguments_only(&self) -> Vec<OsString> {
        self.with_arguments(self.arguments.pnpm_arguments())
    }

    /// `argv` without the arguments only a script can take.
    pub(crate) fn with_declared_arguments_only(&self) -> Vec<OsString> {
        self.with_arguments(self.arguments.declared_arguments())
    }

    fn with_arguments(&self, arguments: Vec<OsString>) -> Vec<OsString> {
        self.head
            .iter()
            .cloned()
            .chain(arguments)
            .collect()
    }
}

/// Where a command's forwarded arguments begin, and whether that command
/// is a script shortcut, the one shape whose arguments can *open* on a
/// `--`, since no script name precedes them.
#[derive(Clone, Copy)]
pub(crate) struct CommandBoundary {
    pub(crate) index: usize,
    pub(crate) is_script_shortcut: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PreCommandPrefixes {
    /// Index of the `pm` prefix token, when present.
    pub(crate) pm: Option<usize>,
    /// Indices `(with_index, current_index)` of a `with current` prefix,
    /// when present.
    pub(crate) with_current: Option<(usize, usize)>,
    /// Index of a `recursive` / `multi` / `m` prefix.
    pub(crate) recursive: Option<usize>,
    command: Option<usize>,
}

impl PreCommandPrefixes {
    pub(crate) fn scan(argv: &[OsString]) -> Self {
        let mut prefixes = Self::default();
        let mut from = 1;
        while let Some(pos) = command_position(argv, from) {
            if prefixes.pm.is_none() && argv[pos] == "pm" {
                prefixes.pm = Some(pos);
                from = pos + 1;
                continue;
            }
            if prefixes.with_current.is_none()
                && argv[pos] == "with"
                && let Some(current) = command_position(argv, pos + 1)
                && argv[current] == "current"
            {
                prefixes.with_current = Some((pos, current));
                from = current + 1;
                continue;
            }
            if prefixes.recursive.is_none()
                && let Some(arg) = argv[pos].to_str()
                && COMMAND_PREFIXES.contains(&arg)
                && command_position(argv, pos + 1).is_some()
            {
                prefixes.recursive = Some(pos);
                from = pos + 1;
                continue;
            }
            prefixes.command = Some(pos);
            break;
        }
        prefixes
    }
}

/// The boundary implied by the command alone, ignoring any `--`.
pub(crate) fn command_boundary(argv: &[OsString]) -> Option<CommandBoundary> {
    let index = command_index(argv)?;
    let Some(arg) = argv[index].to_str() else {
        return Some(CommandBoundary { index, is_script_shortcut: false });
    };
    let Some(subcommand) = matching_subcommand(grammar(), arg) else {
        return Some(CommandBoundary { index: index + 1, is_script_shortcut: false });
    };
    let name = subcommand.get_name();
    if SCRIPT_SHORTCUTS.contains(&name) {
        return Some(CommandBoundary { index: index + 1, is_script_shortcut: true });
    }
    let arity = if COMMANDS_TAKING_A_FOREIGN_COMMAND_LINE.contains(&name) {
        foreign_subcommand_arity(name)
    } else if name == "with" {
        global_arity()
    } else {
        return None;
    };
    let position = next_positional(argv, index + 1, arity)?;
    Some(CommandBoundary { index: position + 1, is_script_shortcut: false })
}

fn foreign_subcommand_arity(name: &str) -> &'static ArgTable {
    static TABLES: std::sync::OnceLock<
        [(&'static str, ArgTable); COMMANDS_TAKING_A_FOREIGN_COMMAND_LINE.len()],
    > = std::sync::OnceLock::new();
    TABLES
        .get_or_init(|| {
            let command = grammar();
            COMMANDS_TAKING_A_FOREIGN_COMMAND_LINE.map(|sub_name| {
                let subcommand = matching_subcommand(command, sub_name)
                    .expect("foreign-command-line subcommand exists in grammar");
                (sub_name, ArgTable::for_subcommand(command, subcommand))
            })
        })
        .iter()
        .find_map(|(sub_name, table)| (*sub_name == name).then_some(table))
        .expect("caller verified `name` is in COMMANDS_TAKING_A_FOREIGN_COMMAND_LINE")
}

pub(crate) fn global_arity() -> &'static ArgTable {
    static ARITY: std::sync::OnceLock<ArgTable> = std::sync::OnceLock::new();
    ARITY.get_or_init(|| ArgTable::top_level(grammar()))
}

pub(crate) fn install_command<'a>(
    cmd: &'a Command,
    argv: &[OsString],
) -> Option<(usize, &'a Command)> {
    let index = command_index(argv)?;
    let command = cmd.find_subcommand(&argv[index])?;
    (command.get_name() == "install").then_some((index, command))
}

pub(crate) fn command_index(argv: &[OsString]) -> Option<usize> {
    PreCommandPrefixes::scan(argv).command
}

fn command_position(argv: &[OsString], from: usize) -> Option<usize> {
    leading::command_position(argv, from, grammar(), global_arity())
}

pub(crate) fn relocate_command_options(argv: Vec<OsString>) -> Vec<OsString> {
    let Some(index) = command_index(&argv).filter(|&index| index > 1) else {
        return argv;
    };
    let Some(command) = grammar().find_subcommand(&argv[index]) else {
        return argv;
    };
    leading::relocate(argv, index, global_arity(), command)
}

/// The index of the first positional at or after `from`, or `None` when the
/// command was given no positional at all.
pub(crate) fn next_positional(argv: &[OsString], from: usize, arity: &ArgTable) -> Option<usize> {
    let mut index = from;
    while index < argv.len() {
        let Some(arg) = argv[index].to_str() else {
            let is_attached_short = attached_short_option_prefix(&argv[index], |short| {
                arity.short_consumes_value(short)
            })
            .is_some();
            if inline_long_option_name(&argv[index]).is_some() || is_attached_short {
                index += 1;
                continue;
            }
            return Some(index);
        };
        if arg == "--" {
            // The separator already ends parsing; nothing after it needs a
            // script name to anchor on.
            return Some(index);
        }
        match option_width(arg, arity) {
            Some(width) => index += width,
            None => return Some(index),
        }
    }
    None
}

/// How many tokens the option and its value occupy.
pub(crate) fn option_width(arg: &str, arity: &ArgTable) -> Option<usize> {
    let rest = arg
        .strip_prefix('-')
        .filter(|rest| !rest.is_empty())?;
    if let Some(long) = rest.strip_prefix('-') {
        return Some(long_option_width(long, arity));
    }
    let consumes_value =
        short_cluster_consumes_value(rest, |short| arity.short_consumes_value(short));
    Some(1 + usize::from(consumes_value))
}

fn long_option_width(long: &str, arity: &ArgTable) -> usize {
    1 + usize::from(!long.contains('=') && arity.long_consumes_value(long).unwrap_or(false))
}

fn matching_subcommand<'a>(command: &'a Command, name: &str) -> Option<&'a Command> {
    command
        .get_subcommands()
        .find(|sub| {
            sub.get_name() == name
                || sub
                    .get_all_aliases()
                    .any(|alias| alias == name)
        })
}

#[cfg(test)]
mod leading_tests;
#[cfg(test)]
mod tests;
