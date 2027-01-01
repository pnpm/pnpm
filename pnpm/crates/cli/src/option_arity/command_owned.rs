//! The arguments a command owns, as opposed to pnpm's top-level options.

use super::{
    ArgTable,
    OptionOwner,
    attached_short_option_prefix,
    scan_option,
};
use crate::os_str_prefix;
use clap::{
    Arg,
    Command,
};
use std::ffi::{
    OsStr,
    OsString,
};

/// Who an argument after the command name belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// One of pnpm's top-level options or settings, or its value.
    Pnpm,
    /// An argument the command's grammar accepts.
    Command,
    /// A positional after which the command takes every remaining token.
    Trailing,
    /// An argument only a script can take: an option the command does not
    /// declare, or a command option without its value.
    Script,
}

/// The arguments after a command name, each with its [`Owner`], in the
/// order typed.
#[derive(Debug, Default)]
pub(crate) struct ArgumentSplit(Vec<(OsString, Owner)>);

impl ArgumentSplit {
    /// What a script that replaces the command receives: everything but
    /// pnpm's options.
    pub(crate) fn script_arguments(&self) -> Vec<OsString> {
        self.owned_by(|owner| owner != Owner::Pnpm)
    }

    /// pnpm's options.
    pub(crate) fn pnpm_arguments(&self) -> Vec<OsString> {
        self.owned_by(|owner| owner == Owner::Pnpm)
    }

    /// Everything the grammar accepts, without what only a script can take.
    pub(crate) fn declared_arguments(&self) -> Vec<OsString> {
        self.owned_by(|owner| owner != Owner::Script)
    }

    pub(crate) fn trailing(tokens: &[OsString]) -> Self {
        Self(
            tokens
                .iter()
                .map(|token| (token.clone(), Owner::Trailing))
                .collect(),
        )
    }

    pub(crate) fn trailing_len(&self) -> usize {
        self.0
            .iter()
            .rev()
            .take_while(|(_, owner)| *owner == Owner::Trailing)
            .count()
    }

    fn owned_by(&self, keep: impl Fn(Owner) -> bool) -> Vec<OsString> {
        self.0
            .iter()
            .filter(|(_, owner)| keep(*owner))
            .map(|(token, _)| token.clone())
            .collect()
    }

    fn push(&mut self, token: OsString, owner: Owner) {
        self.0.push((token, owner));
    }

    fn extend(&mut self, tokens: impl IntoIterator<Item = OsString>, owner: Owner) {
        self.0.extend(
            tokens
                .into_iter()
                .map(|token| (token, owner)),
        );
    }

    fn append(&mut self, other: Self) {
        self.0.extend(other.0);
    }
}

/// `tokens`, the arguments after the `subcommand` token, split by
/// [`Owner`].
///
/// The scan follows clap where it would read a token as pnpm's:
///
/// - A positional naming a nested subcommand (`tasks status`) is scanned
///   against that subcommand's grammar.
/// - Once a positional of `subcommand` that takes hyphen values starts,
///   clap reads every later token as part of it, so the rest is the
///   command's as typed. So is everything from a `--` terminator on.
/// - A short cluster that mixes top-level and command shorts is split, each
///   short with its value (`-fC <dir>` splits into `-f` and `-C <dir>`).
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
            split.push(token.clone(), unscanned_owner(token, top_level));
            index += 1;
            continue;
        };
        let width = value_width(&tokens[index..], scanned.width);
        let end = (index + width).min(tokens.len());
        let option = ScannedOption { tokens: &tokens[index..end], wants_value: scanned.width == 2 };
        split.append(split_option(&option, scanned.owner, top_level, &subcommand_table));
        index = end;
    }
    split
}

pub(super) fn looks_like_option(token: &OsStr) -> bool {
    token.as_encoded_bytes().starts_with(b"-") && token != "-"
}

/// The owner of a token the option scan cannot read. One shaped like a
/// short cluster but not UTF-8 before a value (`-Z<byte>C<dir>`) is pnpm's
/// if a short of pnpm's is in it, so the command line stays an error, and
/// only a script's otherwise. Any other is a positional of the command.
fn unscanned_owner(token: &OsStr, top_level: &ArgTable) -> Owner {
    match (looks_like_option(token), stacks_a_top_level_short(token, top_level)) {
        (false, _) => Owner::Command,
        (true, true) => Owner::Pnpm,
        (true, false) => Owner::Script,
    }
}

/// An option token and its separate value, if it has one.
struct ScannedOption<'a> {
    tokens: &'a [OsString],
    /// Whether the option takes its value from the next token.
    wants_value: bool,
}

impl ScannedOption<'_> {
    fn lacks_value(&self) -> bool {
        self.wants_value && self.tokens.len() < 2
    }
}

/// `width`, the tokens an option spans, less the separate value when that
/// token is shaped like an option. clap reads such a token as an option
/// of its own, since no option of a command a script replaces takes
/// hyphen values.
fn value_width(option: &[OsString], width: usize) -> usize {
    // The rest of the token need not be UTF-8.
    let value_is_an_option = option.get(1).is_some_and(|value| looks_like_option(value));
    if width == 2 && value_is_an_option { 1 } else { width }
}

/// Split `option` given who owns the option.
fn split_option(
    option: &ScannedOption<'_>,
    owner: OptionOwner,
    top_level: &ArgTable,
    subcommand_table: &ArgTable,
) -> ArgumentSplit {
    let Some((token, value)) = option.tokens.split_first() else {
        return ArgumentSplit::default();
    };
    let mut split = ArgumentSplit::default();
    match owner {
        OptionOwner::Subcommand => {
            let cluster = split_cluster(token, top_level, subcommand_table);
            let command_owner = if cluster.value_is_the_command_s && option.lacks_value() {
                Owner::Script
            } else {
                Owner::Command
            };
            split.extend(cluster.pnpm_part, Owner::Pnpm);
            split.extend(cluster.command_part, command_owner);
            let value_owner =
                if cluster.value_is_the_command_s { Owner::Command } else { Owner::Pnpm };
            split.extend(value.iter().cloned(), value_owner);
        }
        OptionOwner::Unknown if is_only_a_script_s(token, top_level) => {
            split.extend(option.tokens.iter().cloned(), Owner::Script);
        }
        OptionOwner::TopLevel | OptionOwner::Unknown => {
            split.extend(option.tokens.iter().cloned(), Owner::Pnpm);
        }
    }
    split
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
        let mut rest = ArgumentSplit::default();
        rest.push(token.clone(), Owner::Command);
        rest.append(split_command_arguments(&tokens[1..], top_level, nested));
        return Some(rest);
    }
    (token == "--" || subcommand.get_positionals().any(takes_hyphen_values)).then(|| {
        ArgumentSplit::trailing(tokens)
    })
}

/// Whether clap reads every later token, hyphens and all, as part of `arg`
/// once it starts.
fn takes_hyphen_values(arg: &Arg) -> bool {
    arg.is_trailing_var_arg_set() || arg.is_allow_hyphen_values_set()
}

/// Keep global shorts in place so later flags can override them.
pub(super) fn split_leading_options(
    mut leading: impl Iterator<Item = OsString>,
    global: &ArgTable,
    local: &ArgTable,
    result: &mut Vec<OsString>,
) -> Vec<OsString> {
    let mut options = Vec::new();
    while let Some(token) = leading.next() {
        let Some(option) = scan_option(&token, global, local) else {
            result.push(token);
            continue;
        };
        let value = if option.width == 2 { leading.next() } else { None };
        if !matches!(option.owner, OptionOwner::Subcommand) {
            result.push(token);
            result.extend(value);
            continue;
        }
        let cluster = split_cluster(&token, global, local);
        result.extend(cluster.pnpm_part);
        options.extend(cluster.command_part);
        if cluster.value_is_the_command_s {
            options.extend(value);
        } else {
            result.extend(value);
        }
    }
    options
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
    let arity = |short| {
        top_level
            .short_consumes_value(short)
            .or_else(|| subcommand_table.short_consumes_value(short))
    };
    let Some((shorts, attached)) = cluster_parts(token, arity) else {
        return whole_token_split(token, top_level);
    };
    let mut owned_shorts = [String::new(), String::new()];
    let mut value_is_the_command_s = false;
    for short in shorts.chars() {
        value_is_the_command_s = top_level.short_consumes_value(short).is_none();
        owned_shorts[usize::from(value_is_the_command_s)].push(short);
    }
    let [pnpm_shorts, command_shorts] = owned_shorts;
    let (pnpm_value, command_value) =
        if value_is_the_command_s { (None, attached) } else { (attached, None) };
    ClusterSplit {
        command_part: short_cluster(&command_shorts, command_value),
        pnpm_part: short_cluster(&pnpm_shorts, pnpm_value),
        value_is_the_command_s,
    }
}

/// The shorts of a cluster up to its first value-taking one, and the value
/// attached to that one, kept as typed. `None` for a long option, or for a
/// cluster that is not UTF-8 before its value.
fn cluster_parts(
    token: &OsStr,
    mut arity: impl FnMut(char) -> Option<bool>,
) -> Option<(String, Option<OsString>)> {
    let Some(text) = token.to_str() else {
        let shorts = attached_short_option_prefix(token, arity)?;
        let attached = os_str_prefix::strip_prefix(token, &format!("-{shorts}"))?;
        return Some((shorts.to_owned(), Some(attached)));
    };
    let shorts = text
        .strip_prefix('-')
        .filter(|shorts| !shorts.starts_with('-'))?;
    let end = shorts
        .char_indices()
        .find(|&(_, short)| arity(short).unwrap_or(false))
        .map(|(offset, short)| offset + short.len_utf8())
        .unwrap_or(shorts.len());
    let attached = Some(&shorts[end..])
        .filter(|rest| !rest.is_empty())
        .map(OsString::from);
    Some((shorts[..end].to_owned(), attached))
}

/// A long option, or a short cluster [`cluster_parts`] cannot read: pnpm's
/// whole if a short of pnpm's is in it, so the command line stays an
/// error, and the command's whole otherwise.
fn whole_token_split(token: &OsStr, top_level: &ArgTable) -> ClusterSplit {
    let is_pnpm_s = stacks_a_top_level_short(token, top_level);
    let (command_part, pnpm_part) =
        if is_pnpm_s { (None, Some(token.to_owned())) } else { (Some(token.to_owned()), None) };
    ClusterSplit { command_part, pnpm_part, value_is_the_command_s: !is_pnpm_s }
}

fn short_cluster(shorts: &str, attached: Option<OsString>) -> Option<OsString> {
    if shorts.is_empty() {
        return None;
    }
    let mut cluster = OsString::from(format!("-{shorts}"));
    cluster.extend(attached);
    Some(cluster)
}

/// Whether an option the grammar does not declare is for a script, and
/// not one of pnpm's.
fn is_only_a_script_s(token: &OsStr, top_level: &ArgTable) -> bool {
    !spells_top_level_option(token) && !stacks_a_top_level_short(token, top_level)
}

/// Whether `token` is a short cluster with one of pnpm's shorts in it.
/// Which of its letters a script means is unknown once one is undeclared,
/// so it stays pnpm's and the command line an error (`-ZC <dir>`).
/// An attached value need not be UTF-8, so the token is read lossily.
fn stacks_a_top_level_short(token: &OsStr, top_level: &ArgTable) -> bool {
    let token = token.to_string_lossy();
    token
        .strip_prefix('-')
        .filter(|shorts| !shorts.starts_with('-'))
        .is_some_and(|shorts| {
            shorts
                .chars()
                .any(|short| top_level.short_consumes_value(short).is_some())
        })
}

pub(super) fn spells_top_level_option(token: &OsStr) -> bool {
    // An inline value need not be UTF-8; only the name is read.
    let token = token.to_string_lossy();
    let Some(long) = token.strip_prefix("--") else {
        return false;
    };
    let name = long.split_once('=').map_or(long, |(name, _)| name);
    name == "silent" || name.starts_with("config.")
}
