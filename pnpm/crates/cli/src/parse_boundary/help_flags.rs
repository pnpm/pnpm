use super::{
    PreCommandPrefixes,
    next_positional_before_separator,
    union_arity,
};
use crate::config_overrides::parse_bool;
use std::ffi::{
    OsStr,
    OsString,
};

pub(crate) enum Invocation {
    Standard(Vec<OsString>),
    JsonHelp(Vec<OsString>),
}

/// Only strip flags for clap's generated text help. JSON help parses its own flags.
/// Clap's text help already lists all commands without the `--all` flag.
pub(crate) fn extract(argv: Vec<OsString>) -> Invocation {
    let Some(index) = help_index(&argv, 1) else {
        return Invocation::Standard(argv);
    };
    if json_enabled(&argv) {
        return Invocation::JsonHelp(argv);
    }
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
            (position <= index || !spells_all_flag(&token)).then_some(token)
        })
        .collect();
    Invocation::Standard(argv)
}

pub(crate) fn requests_json(argv: &[OsString]) -> bool {
    json_enabled(argv) && help_index(argv, PreCommandPrefixes::scan(argv).resume_at).is_some()
}

fn before_separator(argv: &[OsString]) -> &[OsString] {
    argv.split(|arg| arg == "--")
        .next()
        .unwrap_or_default()
}

pub(super) fn json_enabled(argv: &[OsString]) -> bool {
    before_separator(argv)
        .iter()
        .rev()
        .find_map(|arg| json_flag(arg))
        .unwrap_or(false)
}

fn json_flag(token: &OsStr) -> Option<bool> {
    let token = token.to_str()?;
    let (name, enabled) = match token.split_once('=') {
        Some((name, value)) => (name, parse_bool(value)?),
        None => (token, true),
    };
    match name {
        "--json" => Some(enabled),
        "--no-json" => Some(!enabled),
        _ => None,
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
