pub(crate) mod command_owned;
pub(crate) mod leading;

use clap::{
    Arg,
    Command,
};
use std::{
    collections::HashMap,
    ffi::{
        OsStr,
        OsString,
    },
};

/// The long option name before `=` in `--<name>=<value>`, even when
/// `<value>` is not valid UTF-8. Clap splits the option name from its
/// `OsStr` value before decoding the name, so pre-clap scans must too.
pub(crate) fn inline_long_option_name(token: &OsStr) -> Option<&str> {
    let rest = token.as_encoded_bytes().strip_prefix(b"--")?;
    let eq = rest
        .iter()
        .position(|&byte| byte == b'=')?;
    std::str::from_utf8(&rest[..eq])
        .ok()
        .filter(|name| !name.is_empty())
}

/// The ASCII short-option prefix (without the leading `-`) of a token that
/// attaches a non-UTF-8 value directly to a value-taking short option, such
/// as `-C<non-UTF-8>` or `-rC<non-UTF-8>`.
pub(crate) fn attached_short_option_prefix(
    token: &OsStr,
    mut consumes_value: impl FnMut(char) -> Option<bool>,
) -> Option<&str> {
    let rest = token.as_encoded_bytes().strip_prefix(b"-")?;
    if rest.is_empty() || rest.starts_with(b"-") {
        return None;
    }
    for (index, &byte) in rest.iter().enumerate() {
        if !byte.is_ascii() {
            return None;
        }
        if consumes_value(char::from(byte)).unwrap_or(false) {
            return std::str::from_utf8(&rest[..=index]).ok();
        }
    }
    None
}

pub(crate) fn has_package(
    argv: &[OsString],
    top_level: &ArgTable,
    package_options: &ArgTable,
) -> bool {
    let mut index = 0;
    while let Some(token) = argv.get(index) {
        if token == "--" {
            return index + 1 < argv.len();
        }
        let Some(option) = scan_option(token, top_level, package_options) else {
            return token.to_str().is_some();
        };
        // An unknown option may own the next token.
        if matches!(option.owner, OptionOwner::Unknown) {
            return false;
        }
        if matches!(option.owner, OptionOwner::TopLevel)
            && option.width == 1
            && separate_setting_value(token, argv.get(index + 1))
        {
            return false;
        }
        index += option.width;
    }
    false
}

pub(crate) fn separate_setting_value(token: &OsStr, next: Option<&OsString>) -> bool {
    let Some(flag) = token
        .to_str()
        .and_then(|token| token.strip_prefix("--"))
    else {
        return false;
    };
    if flag.contains('=') {
        return false;
    }
    next.is_some_and(|value| {
        value == "true"
            || value == "false"
            || (value == "deep" && flag == "link-workspace-packages")
    })
}

/// How much argv one option token covers, and whether it belongs to the
/// subcommand's grammar rather than the top-level one.
struct ScannedToken {
    width: usize,
    owner: OptionOwner,
}

#[derive(Clone, Copy)]
enum OptionOwner {
    TopLevel,
    Subcommand,
    Unknown,
}

/// Classify an option, including one with an attached non-UTF-8 value.
fn scan_option(
    raw: &OsStr,
    top_level: &ArgTable,
    subcommand_table: &ArgTable,
) -> Option<ScannedToken> {
    let Some(token) = raw.to_str() else {
        return scan_non_utf8_option(raw, top_level, subcommand_table);
    };
    if token == "--" {
        return None;
    }
    if let Some(rest) = token.strip_prefix("--") {
        return Some(scan_long_option(rest, top_level, subcommand_table));
    }
    let rest = token
        .strip_prefix('-')
        .filter(|rest| !rest.is_empty())?;
    Some(scan_short_cluster(rest, top_level, subcommand_table))
}

fn scan_non_utf8_option(
    raw: &OsStr,
    top_level: &ArgTable,
    subcommand_table: &ArgTable,
) -> Option<ScannedToken> {
    if let Some(name) = inline_long_option_name(raw) {
        return Some(scan_long_option_parts(name, true, top_level, subcommand_table));
    }
    let consumes = |short| {
        top_level
            .short_consumes_value(short)
            .or_else(|| subcommand_table.short_consumes_value(short))
    };
    let shorts = attached_short_option_prefix(raw, consumes)?;
    Some(ScannedToken { width: 1, ..scan_short_cluster(shorts, top_level, subcommand_table) })
}

fn scan_long_option(rest: &str, top_level: &ArgTable, subcommand_table: &ArgTable) -> ScannedToken {
    let (name, has_inline_value) = rest
        .split_once('=')
        .map(|(name, _)| (name, true))
        .unwrap_or((rest, false));
    scan_long_option_parts(name, has_inline_value, top_level, subcommand_table)
}

fn scan_long_option_parts(
    name: &str,
    has_inline_value: bool,
    top_level: &ArgTable,
    subcommand_table: &ArgTable,
) -> ScannedToken {
    if let Some(consumes_value) = top_level.long_consumes_value(name) {
        return ScannedToken {
            width: token_width(consumes_value, has_inline_value),
            owner: OptionOwner::TopLevel,
        };
    }
    let Some(consumes_value) = subcommand_table.long_consumes_value(name) else {
        return ScannedToken { width: 1, owner: OptionOwner::Unknown };
    };
    ScannedToken {
        width: token_width(consumes_value, has_inline_value),
        owner: OptionOwner::Subcommand,
    }
}

/// A cluster is judged by every short it stacks, not by its first one:
/// `-rt linux-x64` mixes the global `-r` with `pack-app`'s `-t`, and the whole
/// token has to travel for clap to see the option `pack-app` owns. One
/// short the command does not declare pins the whole cluster, since moving
/// it would hand that short to the command too.
fn scan_short_cluster(
    rest: &str,
    top_level: &ArgTable,
    subcommand_table: &ArgTable,
) -> ScannedToken {
    let mut owner = OptionOwner::TopLevel;
    let consumes_value = short_cluster_consumes_value(rest, |short| {
        if let Some(consumes_value) = top_level.short_consumes_value(short) {
            return Some(consumes_value);
        }
        if let Some(consumes_value) = subcommand_table.short_consumes_value(short) {
            owner = match owner {
                OptionOwner::TopLevel | OptionOwner::Subcommand => OptionOwner::Subcommand,
                OptionOwner::Unknown => OptionOwner::Unknown,
            };
            Some(consumes_value)
        } else {
            owner = OptionOwner::Unknown;
            None
        }
    });
    ScannedToken { width: token_width(consumes_value, false), owner }
}
/// The number of argv tokens an option occupies: itself, plus its value
/// when the value is a separate token rather than `--flag=value` inline.
pub(crate) fn token_width(consumes_value: bool, has_inline_value: bool) -> usize {
    if consumes_value && !has_inline_value { 2 } else { 1 }
}

/// Whether a short-option token consumes the next argv token as its
/// value. `rest` is the token with its leading `-` stripped, and may be a
/// cluster: clap lets boolean shorts stack ahead of a value-taking one
/// (`-rC dir` is `-r -C dir`), and a value written against its option
/// (`-rCdir`) leaves nothing for the next token. `arity` reports whether
/// one short takes a value, or `None` for a short the grammar does not
/// define, which consumes nothing; it is called for exactly the shorts
/// clap parses as options, so a caller can classify them as it scans.
pub(crate) fn short_cluster_consumes_value(
    rest: &str,
    mut arity: impl FnMut(char) -> Option<bool>,
) -> bool {
    let mut shorts = rest.chars();
    while let Some(short) = shorts.next() {
        if arity(short).unwrap_or(false) {
            return shorts.as_str().is_empty();
        }
    }
    false
}

/// Option-name lookup table: long / short spelling → whether the option
/// consumes the next argv token as its value.
#[derive(Debug, Default)]
pub(crate) struct ArgTable {
    longs: HashMap<String, bool>,
    shorts: HashMap<char, bool>,
}

impl ArgTable {
    /// The top-level grammar: everything already valid before the
    /// subcommand, which therefore stays in place. Clap only adds the
    /// automatic `--help` / `-h` at build time, so they are seeded
    /// manually.
    pub(crate) fn top_level(cmd: &Command) -> Self {
        let mut table = Self::default();
        table.longs.insert("help".to_string(), false);
        table.shorts.insert('h', false);
        table.absorb(cmd.get_arguments());
        table
    }

    pub(crate) fn from_subcommands<'a>(commands: impl IntoIterator<Item = &'a Command>) -> Self {
        let mut table = Self::default();
        table.absorb(commands.into_iter().flat_map(Command::get_arguments));
        table
    }

    pub(crate) fn subcommand(cmd: &Command) -> Self {
        Self::from_subcommands([cmd])
    }

    /// The options a command line invoking `subcommand` of `root` accepts:
    /// `root`'s own and `subcommand`'s.
    pub(crate) fn for_subcommand(root: &Command, subcommand: &Command) -> Self {
        let mut table = Self::top_level(root);
        table.absorb(subcommand.get_arguments());
        table
    }

    fn absorb<'a, Args: IntoIterator<Item = &'a Arg>>(&mut self, args: Args) {
        for arg in args {
            let consumes_value = arg.get_action().takes_values()
                && arg.get_num_args().is_none_or(|range| range.takes_values())
                && !arg.is_require_equals_set();
            for long in arg
                .get_long()
                .into_iter()
                .chain(
                    arg.get_all_aliases()
                        .into_iter()
                        .flatten(),
                )
            {
                merge_arity(self.longs.entry(long.to_string()), consumes_value);
            }
            for short in arg
                .get_short()
                .into_iter()
                .chain(
                    arg.get_all_short_aliases()
                        .into_iter()
                        .flatten(),
                )
            {
                merge_arity(self.shorts.entry(short), consumes_value);
            }
        }
    }

    pub(crate) fn long_consumes_value(&self, name: &str) -> Option<bool> {
        self.longs.get(name).copied()
    }

    pub(crate) fn short_consumes_value(&self, short: char) -> Option<bool> {
        self.shorts.get(&short).copied()
    }
}

/// On an arity conflict across subcommands, prefer "does not consume a
/// value": misparsing a value as a flag fails loudly in clap, while
/// consuming a subcommand name as a value would silently derail the
/// whole parse.
fn merge_arity<Key>(entry: std::collections::hash_map::Entry<'_, Key, bool>, consumes_value: bool) {
    entry
        .and_modify(|existing| *existing = *existing && consumes_value)
        .or_insert(consumes_value);
}
