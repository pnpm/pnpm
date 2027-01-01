//! Where pnpm stops parsing argv and starts forwarding it.
//!
//! Every pass that rewrites argv before clap sees it. [`ConfigOverrides::extract`]
//! and [`expand_universal_shorthands`], has to agree on this, or a token
//! meant for a script gets claimed or rewritten on the way through
//! (pnpm/pnpm#13302).
//!
//! [`ConfigOverrides::extract`]: crate::config_overrides::ConfigOverrides::extract
//! [`expand_universal_shorthands`]: crate::shorthands::expand_universal_shorthands

pub(crate) mod help_flags;

use crate::{
    cli_args::grammar,
    flag_relocation::{
        ArgTable,
        attached_short_option_prefix,
        command_owned::{
            ArgumentSplit,
            SplitGrammar,
            split_command_arguments,
        },
        inline_long_option_name,
        short_cluster_consumes_value,
    },
};
use clap::Command;
use std::{
    collections::HashSet,
    ffi::OsString,
};

/// Tracing starts before clap parses the command, including the first startup diagnostics.
pub(crate) fn json_stdout(argv: &[OsString]) -> bool {
    if !help_flags::json_enabled(argv) {
        return false;
    }
    let from = PreCommandPrefixes::scan(argv).resume_at;
    let Some(index) = next_positional_before_separator(argv, from, union_arity()) else {
        return false;
    };
    matches!(argv[index].as_encoded_bytes(), b"help" | b"add" | b"install" | b"i" | b"permissions")
}

/// Commands whose own arguments are unconditionally a foreign command line.
///
/// pnpm's `SPECIALLY_ESCAPED_CMDS` is `run` / `dlx` / `with`; `exec` and
/// `create` join them here because their argv shapes reach the same place.
/// `with` is handled separately in [`command_boundary`], because only some
/// of its invocations forward their arguments to another process.
pub(crate) const COMMANDS_TAKING_A_FOREIGN_COMMAND_LINE: [&str; 4] =
    ["run", "exec", "dlx", "create"];

/// Commands that stand for one named script, whose own arguments are that
/// script's command line.
///
/// pnpm has no command by these names: they reach `run` through the
/// `pnpm <script>` fallback, so the boundary is the token right after the
/// command name; there is no script name to skip, unlike `run`.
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
    /// `None` when `argv` names no command. `names_setting` tells whether
    /// `--<name>` spells a pnpm setting.
    pub(crate) fn of(argv: &'a [OsString], names_setting: fn(&str) -> bool) -> Option<Self> {
        let resume_at = PreCommandPrefixes::scan(argv).resume_at;
        let position = next_positional(argv, resume_at, union_arity())
            .filter(|&position| argv[position] != "--")?;
        let tokens = &argv[position + 1..];
        let command = grammar();
        let top_level = ArgTable::top_level(command);
        let arguments =
            match argv[position].to_str().and_then(|name| matching_subcommand(command, name)) {
                Some(subcommand) => {
                    let split_grammar = SplitGrammar { top_level: &top_level, names_setting };
                    split_command_arguments(tokens, &split_grammar, subcommand)
                }
                None => ArgumentSplit::all_command_s(tokens),
            };
        Some(Self { head: &argv[..=position], arguments })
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

/// Leading `pm` and `with current` prefixes ahead of the invoked command,
/// in whichever order they appear.
///
/// [`crate::pm_prefix`], [`crate::with_current`], [`command_boundary`], and
/// [`subcommand_option_names`] all share this scan so pre-parse passes agree
/// on where top-level and subcommand options end and command prefixes begin.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PreCommandPrefixes {
    /// Index of the `pm` prefix token, when present.
    pub(crate) pm: Option<usize>,
    /// Indices `(with_index, current_index)` of a `with current` prefix,
    /// when present.
    pub(crate) with_current: Option<(usize, usize)>,
    /// Whether a `recursive` / `multi` / `m` prefix was stepped past.
    pub(crate) recursive: bool,
    /// Index at which scanning for the invoked command resumes past any
    /// matched prefixes.
    pub(crate) resume_at: usize,
}

impl PreCommandPrefixes {
    pub(crate) fn scan(argv: &[OsString]) -> Self {
        let arity = union_arity();
        let mut prefixes = Self { pm: None, with_current: None, recursive: false, resume_at: 1 };
        while let Some(pos) = next_positional_before_separator(argv, prefixes.resume_at, arity) {
            if prefixes.pm.is_none() && argv[pos] == "pm" {
                prefixes.pm = Some(pos);
                prefixes.resume_at = pos + 1;
                continue;
            }
            if prefixes.with_current.is_none()
                && argv[pos] == "with"
                && let Some(current) = next_positional_before_separator(argv, pos + 1, arity)
                && argv[current] == "current"
            {
                prefixes.with_current = Some((pos, current));
                prefixes.resume_at = current + 1;
                continue;
            }
            if !prefixes.recursive
                && let Some(arg) = argv[pos].to_str()
                && COMMAND_PREFIXES.contains(&arg)
                && next_positional_before_separator(argv, pos + 1, arity).is_some()
            {
                prefixes.recursive = true;
                prefixes.resume_at = pos + 1;
                continue;
            }
            break;
        }
        prefixes
    }
}

/// The boundary implied by the command alone, ignoring any `--`.
pub(crate) fn command_boundary(argv: &[OsString]) -> Option<CommandBoundary> {
    let command = grammar();
    let arity = union_arity();
    let prefixes = PreCommandPrefixes::scan(argv);
    let mut index = prefixes.resume_at;
    let mut prefix_allowed = !prefixes.recursive;
    while let Some(positional) = next_positional(argv, index, arity) {
        let Some(arg) = argv[positional].to_str() else {
            return Some(CommandBoundary { index: positional, is_script_shortcut: false });
        };
        if arg == "--" {
            // The separator governs from here; see `passthrough_from`.
            return None;
        }
        if is_command_prefix(arg, prefix_allowed) {
            prefix_allowed = false;
            index = positional + 1;
            continue;
        }
        match subcommand_scan(argv, positional, (command, arg), arity)? {
            SubcommandScan::Boundary(boundary) => return Some(boundary),
            SubcommandScan::PnpmOwned => return None,
            SubcommandScan::Resume(resume_at) => {
                index = resume_at;
                prefix_allowed = true;
            }
        }
    }
    None
}

/// A prefix word such as `pnpm pm <cmd>`, which stands ahead of the
/// command it qualifies and only ahead of the first one.
fn is_command_prefix(arg: &str, prefix_allowed: bool) -> bool {
    prefix_allowed && COMMAND_PREFIXES.contains(&arg)
}

/// What the scan finds at a known subcommand.
enum SubcommandScan {
    /// The command's forwarded arguments begin here.
    Boundary(CommandBoundary),
    /// The command parses its own arguments, so pnpm owns the rest.
    PnpmOwned,
    /// Resume the scan at this index.
    Resume(usize),
}

fn subcommand_scan(
    argv: &[OsString],
    index: usize,
    (command, arg): (&Command, &str),
    arity: &ArgTable,
) -> Option<SubcommandScan> {
    // Clap adds help after this scan. JSON help accepts global options
    // such as `--env-file` on either side of the command name.
    if arg == "help" && help_flags::json_enabled(argv) {
        return Some(SubcommandScan::PnpmOwned);
    }
    let Some(subcommand) = matching_subcommand(command, arg) else {
        // Names no command: the `pnpm <script>` fallback.
        return Some(SubcommandScan::Boundary(CommandBoundary {
            index: index + 1,
            is_script_shortcut: false,
        }));
    };
    let name = subcommand.get_name();
    if COMMANDS_TAKING_A_FOREIGN_COMMAND_LINE.contains(&name) {
        let index = next_positional(argv, index + 1, foreign_subcommand_arity(name))? + 1;
        return Some(SubcommandScan::Boundary(CommandBoundary {
            index,
            is_script_shortcut: false,
        }));
    }
    if SCRIPT_SHORTCUTS.contains(&name) {
        return Some(SubcommandScan::Boundary(CommandBoundary {
            index: index + 1,
            is_script_shortcut: true,
        }));
    }
    if name != "with" {
        return Some(SubcommandScan::PnpmOwned);
    }
    // `with` splits on its version. Any version but `current` execs a child
    // pnpm, whose command line is its own, so stripping an override there
    // would lose it.
    let version = next_positional(argv, index + 1, arity)?;
    if argv[version] != "current" {
        return Some(SubcommandScan::Boundary(CommandBoundary {
            index: version + 1,
            is_script_shortcut: false,
        }));
    }
    // `with current` is spliced into pnpm's own argv by
    // [`crate::with_current::rewrite`] after [`crate::env_file`] runs, so
    // resume the scan just past it: whatever boundary the nested command line
    // has is the one that applies, and pnpm still owns everything ahead of it.
    Some(SubcommandScan::Resume(version + 1))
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

/// The long options (including aliases) that the command named in `argv`
/// declares itself.
///
/// A setting spelled like one of them belongs to the command: nopt merges
/// the universal setting table with the invoked command's own table, and
/// the command's entry is the one its handler reads (`pnpm clean
/// --lockfile` removes lockfiles rather than turning the `lockfile`
/// setting on). Empty when argv names no known command.
///
/// The command is the one pnpm resolves, which is `add` for an `install`
/// given a package name; see [`install_as_add`]. That rewrite runs after
/// the settings are extracted, so resolving here the same way is what
/// keeps `pnpm install <pkg> --offline` from reaching `add`'s grammar with
/// an option only `install` declares.
///
/// [`install_as_add`]: crate::install_as_add
pub(crate) fn subcommand_option_names(argv: &[OsString]) -> HashSet<&'static str> {
    let command = grammar();
    let arity = union_arity();
    let mut index = PreCommandPrefixes::scan(argv).resume_at;
    while let Some(positional) = next_positional(argv, index, arity) {
        let Some(name) = argv[positional]
            .to_str()
            .filter(|name| *name != "--")
        else {
            break;
        };
        if COMMAND_PREFIXES.contains(&name) {
            index = positional + 1;
            continue;
        }
        let Some(mut subcommand) = matching_subcommand(command, name) else {
            break;
        };
        if subcommand.get_name() == "install" && names_a_package(argv, positional + 1, arity) {
            subcommand = matching_subcommand(command, "add").expect("`add` is a subcommand");
        }
        return subcommand
            .get_arguments()
            .flat_map(|arg| {
                arg.get_long()
                    .into_iter()
                    .chain(
                        arg.get_all_aliases()
                            .into_iter()
                            .flatten(),
                    )
            })
            .collect();
    }
    HashSet::new()
}

/// The arity view the pre-clap passes share: the top-level grammar with
/// every subcommand's options folded in, because the command is not known
/// yet. Both halves of the union (a global lives on the top-level
/// command, a command's own options on its subcommand) and both are
/// derived from the static [`grammar`], so the table is built once.
pub(crate) fn union_arity() -> &'static ArgTable {
    static ARITY: std::sync::OnceLock<ArgTable> = std::sync::OnceLock::new();
    ARITY.get_or_init(|| {
        let command = grammar();
        let mut arity = ArgTable::top_level(command);
        arity.absorb_subcommands(command);
        arity
    })
}

/// Whether a positional follows `from`. nopt strips the `--` terminator
/// and treats what follows as positionals, so `pnpm install -- <pkg>`
/// names a package too.
fn names_a_package(argv: &[OsString], from: usize, arity: &ArgTable) -> bool {
    next_positional(argv, from, arity)
        .is_some_and(|index| argv[index] != "--" || index + 1 < argv.len())
}

fn next_positional_before_separator(
    argv: &[OsString],
    from: usize,
    arity: &ArgTable,
) -> Option<usize> {
    next_positional(argv, from, arity).filter(|&index| argv[index] != "--")
}

/// The index of the first positional at or after `from`, or `None` when the
/// command was given no positional at all.
fn next_positional(argv: &[OsString], from: usize, arity: &ArgTable) -> Option<usize> {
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
        match option_width(arg, next_token(argv, index), arity) {
            Some(width) => index += width,
            None => return Some(index),
        }
    }
    None
}

/// The token after the one at `index`, as far as it can be classified.
fn next_token(argv: &[OsString], index: usize) -> Option<&str> {
    argv.get(index + 1)
        .and_then(|token| token.to_str())
}

/// The number of argv slots `arg` occupies when it is an option, or `None`
/// when it is a positional. `next` is the token after it, which decides
/// the width of a bare boolean setting flag.
///
/// Arity comes from clap rather than a hand-listed set of option names: a
/// value-taking option missing from such a list makes its *value* look like
/// a positional, which lands the boundary on the wrong token
/// (`pnpm dlx --package cowsay --silent cowsay` would forward pnpm's own
/// `--silent`). The union across subcommands is what the pre-clap passes
/// have to work with, since the command is not yet known.
pub(crate) fn option_width(arg: &str, next: Option<&str>, arity: &ArgTable) -> Option<usize> {
    let rest = arg
        .strip_prefix('-')
        .filter(|rest| !rest.is_empty())?;
    if let Some(long) = rest.strip_prefix('-') {
        return Some(long_option_width(long, next, arity));
    }
    let consumes_value =
        short_cluster_consumes_value(rest, |short| arity.short_consumes_value(short));
    Some(1 + usize::from(consumes_value))
}

/// [`option_width`] for a `--long` option, given the token after it and
/// the option name with its `--` already stripped.
fn long_option_width(long: &str, next: Option<&str>, arity: &ArgTable) -> usize {
    // `--config.<key>=<value>` is always self-contained.
    if long.starts_with("config.") {
        return 1;
    }
    // An inline value is self-contained whatever the option's arity.
    let Some(name) = long
        .split_once('=')
        .map(|_| None)
        .unwrap_or(Some(long))
    else {
        return 1;
    };
    // A setting spelled as a bare flag is stripped by
    // [`ConfigOverrides::extract`], which computes this boundary, so clap
    // declares no arity for it and the setting table answers instead, with
    // the same next-token rule extraction applies.
    if crate::config_overrides::bare_boolean_setting_claims(name, next) {
        return 2;
    }
    // Clap goes first for every other shape: a command that declares the
    // same option owns it, there and here.
    match arity.long_consumes_value(name) {
        Some(consumes_value) => 1 + usize::from(consumes_value),
        None => crate::config_overrides::bare_setting_flag_width(name, next),
    }
}

/// The subcommand `name` resolves to, whether by its own name or an alias.
///
/// Takes the already-built `command`: assembling the clap tree is the
/// expensive part of this module, and one boundary computation must not pay
/// for it more than once.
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
mod tests;
