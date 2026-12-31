//! Command options may precede the command that declares them.
use super::{
    ArgTable,
    OptionOwner,
    command_owned::{
        looks_like_option,
        spells_top_level_option,
        split_leading_options,
    },
    scan_option,
};
use clap::Command;
use std::{
    collections::HashMap,
    ffi::OsString,
    sync::OnceLock,
};

pub(crate) fn command_position(
    argv: &[OsString],
    from: usize,
    root: &Command,
    global: &ArgTable,
) -> Option<usize> {
    let prefix = global_prefix(argv, from, global);
    let Some(unknown) = prefix.first_unknown else {
        return prefix.position;
    };
    // A conflicting short such as -o is a switch for add and takes a path
    // for pack-app. Only the invoked command can tell where its value ends.
    let mut positions = HashMap::new();
    for (index, token) in argv
        .iter()
        .enumerate()
        .skip(unknown + 1)
    {
        if token == "--" {
            break;
        }
        let Some(command) = root.find_subcommand(token) else {
            continue;
        };
        let position = positions
            .entry(command.get_name())
            .or_insert_with(|| {
                let local = ArgTable::subcommand(command);
                scan(argv, from, global, &local).declared_position()
            });
        if *position == Some(index) {
            return Some(index);
        }
    }
    // Preserve the command boundary for scripts and invalid options.
    static UNION: OnceLock<ArgTable> = OnceLock::new();
    let union = UNION.get_or_init(|| ArgTable::from_subcommands(root.get_subcommands()));
    scan(argv, from, global, union).position
}

#[derive(Default)]
struct Prefix {
    position: Option<usize>,
    first_unknown: Option<usize>,
}

impl Prefix {
    fn declared_position(self) -> Option<usize> {
        self.position.filter(|_| self.first_unknown.is_none())
    }
}

fn global_prefix(argv: &[OsString], from: usize, global: &ArgTable) -> Prefix {
    static EMPTY: OnceLock<ArgTable> = OnceLock::new();
    scan(argv, from, global, EMPTY.get_or_init(ArgTable::default))
}

fn scan(argv: &[OsString], mut index: usize, global: &ArgTable, local: &ArgTable) -> Prefix {
    let mut prefix = Prefix::default();
    while let Some(token) = argv.get(index) {
        if token == "--" {
            break;
        }
        let Some(option) = scan_option(token, global, local) else {
            if looks_like_option(token) {
                prefix.first_unknown.get_or_insert(index);
            }
            prefix.position = Some(index);
            break;
        };
        if matches!(option.owner, OptionOwner::Unknown) && !spells_top_level_option(token) {
            prefix.first_unknown.get_or_insert(index);
        }
        index += option.width;
    }
    prefix
}

pub(crate) fn relocate(
    argv: Vec<OsString>,
    index: usize,
    global: &ArgTable,
    command: &Command,
) -> Vec<OsString> {
    if global_prefix(&argv, 1, global).first_unknown.is_none() {
        return argv;
    }
    let local = ArgTable::subcommand(command);
    let mut args = argv.into_iter();
    let mut result = Vec::with_capacity(args.len());
    result.extend(args.next());
    let options = split_leading_options(args.by_ref().take(index - 1), global, &local, &mut result);
    result.extend(args.next());
    result.extend(options);
    result.extend(args);
    result
}
