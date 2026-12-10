//! The arguments a command owns, as opposed to pnpm's top-level options.

use super::{
    ArgTable,
    OptionOwner,
    scan_option,
};
use crate::config_overrides::names_setting;
use clap::{
    Arg,
    Command,
};
use std::ffi::{
    OsStr,
    OsString,
};

/// `tokens`, the arguments after the `subcommand` token, split between the
/// command and pnpm's top-level options with their values.
///
/// The scan follows clap where it would read a token as pnpm's:
///
/// - A positional naming a nested subcommand (`tasks status`) is scanned
///   against that subcommand's grammar.
/// - Once a positional of `subcommand` that takes hyphen values starts,
///   clap reads every later token as part of it, so the rest is the
///   command's as typed. So is everything from a `--` terminator on.
/// - A short cluster that mixes top-level and command shorts is split, each
///   short with its value (`-fC <dir>` splits into `-f` and `-C<dir>`).
/// - The `--silent` shorthand and the generated `--no-<flag>` negation of a
///   top-level flag are pnpm's too, though the grammar declares neither.
pub(crate) fn split_command_arguments(
    tokens: &[OsString],
    top_level: &ArgTable,
    subcommand: &Command,
) -> ArgumentSplit {
    let subcommand_table = ArgTable::subcommand(subcommand);
    let mut split = ArgumentSplit::default();
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        let Some(scanned) = scan_option(token, top_level, &subcommand_table) else {
            if let Some(rest) = positional_rest(&tokens[index..], top_level, subcommand) {
                split.append(rest);
                break;
            }
            split.command.push(token.clone());
            index += 1;
            continue;
        };
        let end = (index + value_width(&tokens[index..], scanned.width)).min(tokens.len());
        split.append(split_option(
            &tokens[index..end],
            scanned.owner,
            top_level,
            &subcommand_table,
        ));
        index = end;
    }
    split
}

/// `width`, the tokens an option spans, less the separate value when that
/// token is shaped like an option. clap reads such a token as an option
/// of its own, since no option of a command a script replaces takes
/// hyphen values.
fn value_width(option: &[OsString], width: usize) -> usize {
    let value_is_an_option = option
        .get(1)
        .and_then(|value| value.to_str())
        .filter(|value| value.starts_with('-'))
        .is_some_and(|value| value != "-");
    if width == 2 && value_is_an_option { 1 } else { width }
}

/// The arguments after a command name, by whom they belong to.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ArgumentSplit {
    /// The command's options and positionals.
    pub(crate) command: Vec<OsString>,
    /// pnpm's top-level options and their values.
    pub(crate) pnpm: Vec<OsString>,
}

impl ArgumentSplit {
    fn append(&mut self, other: Self) {
        self.command.extend(other.command);
        self.pnpm.extend(other.pnpm);
    }
}

/// Split `option` (the option token and its separate value, if any) given
/// who owns the option.
fn split_option(
    option: &[OsString],
    owner: OptionOwner,
    top_level: &ArgTable,
    subcommand_table: &ArgTable,
) -> ArgumentSplit {
    let Some((token, value)) = option.split_first() else {
        return ArgumentSplit::default();
    };
    match owner {
        OptionOwner::Subcommand => {
            let cluster = split_cluster(token, top_level, subcommand_table);
            let (command_value, pnpm_value) =
                if cluster.value_is_the_command_s { (value, &[][..]) } else { (&[][..], value) };
            ArgumentSplit {
                command: cluster.command_part
                    .into_iter()
                    .chain(command_value.iter().cloned())
                    .collect(),
                pnpm: cluster.pnpm_part
                    .into_iter()
                    .chain(pnpm_value.iter().cloned())
                    .collect(),
            }
        }
        OptionOwner::Unknown if !spells_top_level_option(token, top_level) => {
            ArgumentSplit { command: option.to_vec(), pnpm: Vec::new() }
        }
        OptionOwner::TopLevel | OptionOwner::Unknown => {
            ArgumentSplit { command: Vec::new(), pnpm: option.to_vec() }
        }
    }
}

/// What a positional at the head of `tokens` makes of the rest, or `None`
/// when the scan goes on after it: a `--` or the start of a trailing
/// positional that takes hyphen values keeps the rest as typed, and a
/// nested subcommand scans it.
fn positional_rest(
    tokens: &[OsString],
    top_level: &ArgTable,
    subcommand: &Command,
) -> Option<ArgumentSplit> {
    let token = tokens.first()?;
    if let Some(nested) = token
        .to_str()
        .and_then(|name| subcommand.find_subcommand(name))
    {
        let mut rest = ArgumentSplit { command: vec![token.clone()], pnpm: Vec::new() };
        rest.append(split_command_arguments(&tokens[1..], top_level, nested));
        return Some(rest);
    }
    (token == "--" || subcommand.get_positionals().any(takes_hyphen_values)).then(|| {
        ArgumentSplit { command: tokens.to_vec(), pnpm: Vec::new() }
    })
}

/// Whether clap reads every later token, hyphens and all, as part of `arg`
/// once it starts.
fn takes_hyphen_values(arg: &Arg) -> bool {
    arg.is_trailing_var_arg_set() || arg.is_allow_hyphen_values_set()
}

/// A command-owned option token, split by owner.
struct ClusterSplit {
    /// The token, or the command's shorts of a mixed short cluster. `None`
    /// when no short of it is the command's.
    command_part: Option<OsString>,
    /// The top-level shorts of a mixed short cluster.
    pnpm_part: Option<OsString>,
    /// Whether the separate value token after it, if it takes one, is the
    /// command's.
    value_is_the_command_s: bool,
}

/// Split a short cluster by owner. A short that takes a value ends the
/// cluster: the rest of the token, or else the next one, is its value and
/// goes with it. Any other option is the command's whole.
fn split_cluster(token: &OsStr, top_level: &ArgTable, subcommand_table: &ArgTable) -> ClusterSplit {
    let Some(shorts) = token
        .to_str()
        .filter(|token| !token.starts_with("--"))
        .and_then(|token| token.strip_prefix('-'))
    else {
        return ClusterSplit {
            command_part: Some(token.to_owned()),
            pnpm_part: None,
            value_is_the_command_s: true,
        };
    };
    let mut owned_shorts = [String::new(), String::new()];
    let mut value_is_the_command_s = false;
    for (offset, short) in shorts.char_indices() {
        let top_level_takes = top_level.short_consumes_value(short);
        let is_command_short = top_level_takes.is_none();
        let owned = &mut owned_shorts[usize::from(is_command_short)];
        owned.push(short);
        if top_level_takes
            .or_else(|| subcommand_table.short_consumes_value(short))
            .unwrap_or(false)
        {
            owned.push_str(&shorts[offset + short.len_utf8()..]);
            value_is_the_command_s = is_command_short;
            break;
        }
    }
    let [pnpm_shorts, command_shorts] = owned_shorts;
    ClusterSplit {
        command_part: short_cluster(&command_shorts),
        pnpm_part: short_cluster(&pnpm_shorts),
        value_is_the_command_s,
    }
}

fn short_cluster(shorts: &str) -> Option<OsString> {
    (!shorts.is_empty()).then(|| OsString::from(format!("-{shorts}")))
}

/// Whether `token` is an option of pnpm's that the grammar does not declare:
/// the `--silent` shorthand, the `--no-<flag>` negation of a top-level
/// flag, or a setting, with or without an inline value.
fn spells_top_level_option(token: &OsStr, top_level: &ArgTable) -> bool {
    let Some(long) = token
        .to_str()
        .and_then(|token| token.strip_prefix("--"))
    else {
        return false;
    };
    let name = long.split_once('=').map_or(long, |(name, _)| name);
    name == "silent"
        || names_setting(name)
        || name
            .strip_prefix("no-")
            .is_some_and(|flag| !top_level.long_consumes_value(flag).unwrap_or(true))
}
