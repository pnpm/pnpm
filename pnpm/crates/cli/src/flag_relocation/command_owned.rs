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
/// - Once a trailing var-arg positional of `subcommand` starts, clap reads
///   every later token as part of it, so the rest is kept as typed. So is
///   everything from a `--` terminator on.
/// - A short cluster that mixes top-level and command shorts keeps only the
///   command's (`-yf` keeps `-f`).
/// - The `--silent` shorthand and the generated `--no-<flag>` negation of a
///   top-level flag are pnpm's too, though the grammar declares neither.
pub(crate) fn command_owned_arguments(
    tokens: &[OsString],
    top_level: &ArgTable,
    subcommand: &Command,
) -> Vec<OsString> {
    let subcommand_table = ArgTable::subcommand(subcommand);
    let takes_trailing_var_arg = subcommand.get_positionals().any(Arg::is_trailing_var_arg_set);
    let mut kept = Vec::with_capacity(tokens.len());
    let mut index = 0;
    while let Some(token) = tokens.get(index) {
        let Some(scanned) = scan_option(token, top_level, &subcommand_table) else {
            if token == "--" || takes_trailing_var_arg {
                kept.extend_from_slice(&tokens[index..]);
                break;
            }
            kept.push(token.clone());
            index += 1;
            continue;
        };
        let end = (index + scanned.width).min(tokens.len());
        match scanned.owner {
            OptionOwner::TopLevel => {}
            OptionOwner::Subcommand => {
                kept.extend(command_shorts_of_cluster(token, top_level, &subcommand_table));
                kept.extend_from_slice(&tokens[index + 1..end]);
            }
            OptionOwner::Unknown if spells_top_level_option(token, top_level) => {}
            OptionOwner::Unknown => kept.extend_from_slice(&tokens[index..end]),
        }
        index = end;
    }
    kept
}

/// `token` with the top-level shorts of a valueless short cluster left out,
/// or `None` when none of its shorts is the command's. Any other option is
/// returned as is.
fn command_shorts_of_cluster(
    token: &OsStr,
    top_level: &ArgTable,
    subcommand_table: &ArgTable,
) -> Option<OsString> {
    let Some(shorts) = token
        .to_str()
        .filter(|token| !token.starts_with("--"))
        .and_then(|token| token.strip_prefix('-'))
    else {
        return Some(token.to_owned());
    };
    if shorts
        .chars()
        .any(|short| subcommand_table.short_consumes_value(short).unwrap_or(false))
    {
        return Some(token.to_owned());
    }
    let command_shorts: String = shorts
        .chars()
        .filter(|&short| top_level.short_consumes_value(short).is_none())
        .collect();
    (!command_shorts.is_empty()).then(|| OsString::from(format!("-{command_shorts}")))
}

/// Whether `token` is an option of pnpm's that the grammar does not declare:
/// the `--silent` shorthand, or the `--no-<flag>` negation of a top-level
/// flag.
fn spells_top_level_option(token: &OsStr, top_level: &ArgTable) -> bool {
    let Some(long) = token
        .to_str()
        .and_then(|token| token.strip_prefix("--"))
    else {
        return false;
    };
    long == "silent"
        || long
            .strip_prefix("no-")
            .is_some_and(|flag| !top_level.long_consumes_value(flag).unwrap_or(true))
}
