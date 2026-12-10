//! The arguments a command owns, as opposed to pnpm's top-level options.

use super::{
    ArgTable,
    OptionOwner,
    scan_option,
};
use clap::{
    Arg,
    Command,
};
use std::ffi::{
    OsStr,
    OsString,
};

/// `tokens`, the arguments after the `subcommand` token, without the options
/// of the top-level grammar and their values.
///
/// The scan follows clap where it would read a token as pnpm's:
///
/// - A positional naming a nested subcommand (`tasks status`) is scanned
///   against that subcommand's grammar.
/// - Once a positional of `subcommand` that takes hyphen values starts,
///   clap reads every later token as part of it, so the rest is kept as
///   typed. So is everything from a `--` terminator on.
/// - A short cluster that mixes top-level and command shorts keeps only the
///   command's, each with its value (`-fC <dir>` keeps `-f`).
/// - The `--silent` shorthand and the generated `--no-<flag>` negation of a
///   top-level flag are pnpm's too, though the grammar declares neither.
pub(crate) fn command_owned_arguments(
    tokens: &[OsString],
    top_level: &ArgTable,
    subcommand: &Command,
) -> Vec<OsString> {
    let subcommand_table = ArgTable::subcommand(subcommand);
    let mut kept = Vec::with_capacity(tokens.len());
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        let Some(scanned) = scan_option(token, top_level, &subcommand_table) else {
            if let Some(rest) = positional_rest(&tokens[index..], top_level, subcommand) {
                kept.extend(rest);
                break;
            }
            kept.push(token.clone());
            index += 1;
            continue;
        };
        let end = (index + scanned.width).min(tokens.len());
        kept.extend(command_part_of_option(
            &tokens[index..end],
            scanned.owner,
            top_level,
            &subcommand_table,
        ));
        index = end;
    }
    kept
}

/// The tokens of `option` (the option token and its separate value, if
/// any) that stay the command's, given who owns the option.
fn command_part_of_option(
    option: &[OsString],
    owner: OptionOwner,
    top_level: &ArgTable,
    subcommand_table: &ArgTable,
) -> Vec<OsString> {
    let Some((token, value)) = option.split_first() else {
        return Vec::new();
    };
    match owner {
        OptionOwner::Subcommand => {
            let split = split_cluster(token, top_level, subcommand_table);
            let value = if split.keeps_value { value } else { &[] };
            split.command_part
                .into_iter()
                .chain(value.iter().cloned())
                .collect()
        }
        OptionOwner::Unknown if !spells_top_level_option(token, top_level) => option.to_vec(),
        OptionOwner::TopLevel | OptionOwner::Unknown => Vec::new(),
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
) -> Option<Vec<OsString>> {
    let token = tokens.first()?;
    if let Some(nested) = token
        .to_str()
        .and_then(|name| subcommand.find_subcommand(name))
    {
        let mut rest = vec![token.clone()];
        rest.extend(command_owned_arguments(&tokens[1..], top_level, nested));
        return Some(rest);
    }
    (token == "--" || subcommand.get_positionals().any(takes_hyphen_values)).then(|| {
        tokens.to_vec()
    })
}

/// Whether clap reads every later token, hyphens and all, as part of `arg`
/// once it starts.
fn takes_hyphen_values(arg: &Arg) -> bool {
    arg.is_trailing_var_arg_set() || arg.is_allow_hyphen_values_set()
}

/// The part of a command-owned option token that stays the command's.
struct ClusterSplit {
    /// The token, or the command's shorts of a mixed short cluster. `None`
    /// when no short of it is the command's.
    command_part: Option<OsString>,
    /// Whether the separate value token after it, if it takes one, is the
    /// command's.
    keeps_value: bool,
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
        return ClusterSplit { command_part: Some(token.to_owned()), keeps_value: true };
    };
    let mut command_shorts = String::new();
    let mut keeps_value = false;
    for (offset, short) in shorts.char_indices() {
        let top_level_takes = top_level.short_consumes_value(short);
        let is_command_short = top_level_takes.is_none();
        if is_command_short {
            command_shorts.push(short);
        }
        if top_level_takes
            .or_else(|| subcommand_table.short_consumes_value(short))
            .unwrap_or(false)
        {
            if is_command_short {
                command_shorts.push_str(&shorts[offset + short.len_utf8()..]);
            }
            keeps_value = is_command_short;
            break;
        }
    }
    let command_part =
        (!command_shorts.is_empty()).then(|| OsString::from(format!("-{command_shorts}")));
    ClusterSplit { command_part, keeps_value }
}

/// Whether `token` is an option of pnpm's that the grammar does not declare:
/// the `--silent` shorthand, or the `--no-<flag>` negation of a top-level
/// flag, with or without an inline value.
fn spells_top_level_option(token: &OsStr, top_level: &ArgTable) -> bool {
    let Some(long) = token
        .to_str()
        .and_then(|token| token.strip_prefix("--"))
    else {
        return false;
    };
    let name = long.split_once('=').map_or(long, |(name, _)| name);
    name == "silent"
        || name
            .strip_prefix("no-")
            .is_some_and(|flag| !top_level.long_consumes_value(flag).unwrap_or(true))
}
