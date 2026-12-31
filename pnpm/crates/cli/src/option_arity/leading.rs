//! Command options may precede the command that declares them.
use super::{
    ArgTable,
    OptionOwner,
    scan_option,
};
use clap::Command;
use std::{
    ffi::OsString,
    sync::OnceLock,
};

pub(crate) fn command_position(
    argv: &[OsString],
    from: usize,
    root: &Command,
    global: &ArgTable,
) -> Option<usize> {
    static EMPTY: OnceLock<ArgTable> = OnceLock::new();
    let (index, unknown) = scan(argv, from, global, EMPTY.get_or_init(ArgTable::default))?;
    if !unknown {
        return Some(index);
    }
    static UNION: OnceLock<ArgTable> = OnceLock::new();
    let union = UNION.get_or_init(|| ArgTable::from_subcommands(root.get_subcommands()));
    let (first, unknown) = scan(argv, from, global, union)?;
    if unknown {
        return Some(first);
    }
    // A conflicting short such as -o is a switch for add and takes a path
    // for pack-app. Only retry commands actually named on this line.
    for index in first..argv.len() {
        if argv[index] == "--" {
            break;
        }
        let Some(command) = root.find_subcommand(&argv[index]) else {
            continue;
        };
        let table = ArgTable::subcommand(command);
        if scan(argv, from, global, &table) == Some((index, false)) {
            return Some(index);
        }
    }
    Some(first)
}

/// Index of the first positional and whether any option was undeclared.
fn scan(
    argv: &[OsString],
    mut index: usize,
    global: &ArgTable,
    local: &ArgTable,
) -> Option<(usize, bool)> {
    let mut unknown = false;
    while let Some(token) = argv.get(index) {
        if token == "--" {
            return None;
        }
        let Some(option) = scan_option(token, global, local) else {
            return Some((index, unknown));
        };
        unknown |= matches!(option.owner, OptionOwner::Unknown)
            && !token.as_encoded_bytes().starts_with(b"--config.");
        index += option.width;
    }
    None
}

pub(crate) fn relocate(
    mut argv: Vec<OsString>,
    index: usize,
    global: &ArgTable,
    command: &Command,
) -> Vec<OsString> {
    let local = ArgTable::subcommand(command);
    let mut value_owner = None;
    let options: Vec<_> = argv
        .extract_if(1..index, |token| {
            if let Some(owner) = value_owner.take() {
                return matches!(owner, OptionOwner::Subcommand);
            }
            let Some(option) = scan_option(token, global, &local) else {
                return false;
            };
            if option.width == 2 {
                value_owner = Some(option.owner);
            }
            matches!(option.owner, OptionOwner::Subcommand)
        })
        .collect();
    if !options.is_empty() {
        let after_command = index + 1 - options.len();
        argv.splice(after_command..after_command, options);
    }
    argv
}
