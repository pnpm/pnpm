use crate::cli_args::{
    accepts_run_options,
    visible_possible_values,
};
use clap::{
    Arg,
    Command,
};
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Help<'a> {
    schema_version: u32,
    pnpm_version: &'static str,
    path: Vec<&'a str>,
    #[serde(flatten)]
    command: Summary<'a>,
    subcommands: Vec<Summary<'a>>,
    positionals: Vec<Positional<'a>>,
    options: Vec<OptionHelp>,
}

#[derive(Serialize)]
struct Summary<'a> {
    name: &'a str,
    aliases: Vec<&'a str>,
    description: String,
}

#[derive(Serialize)]
struct Positional<'a> {
    name: &'a str,
    #[serde(flatten)]
    argument: Argument,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OptionHelp {
    names: Vec<String>,
    requires_equals: bool,
    #[serde(flatten)]
    argument: Argument,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Argument {
    description: String,
    required: bool,
    min_values: usize,
    max_values: Option<usize>,
    allowed_values: Vec<String>,
}

pub(super) fn print(command: &Command, path: Vec<&str>) {
    let show_parallel = path.first().is_none_or(|name| accepts_run_options(name));
    let mut positionals = Vec::new();
    let mut options = Vec::new();
    for arg in command
        .get_arguments()
        .filter(|arg| !arg.is_hide_set())
    {
        if arg.is_positional() {
            let name = match arg.get_value_names() {
                Some([first, ..]) => first.as_str(),
                _ => arg.get_id().as_str(),
            };
            positionals.push(Positional { name, argument: argument(arg) });
        } else if show_parallel || arg.get_long() != Some("parallel") {
            options.push(option(arg));
        }
    }
    let report = Help {
        schema_version: 1,
        pnpm_version: pnpm_config::PNPM_VERSION,
        path,
        command: summary(command),
        subcommands: command
            .get_subcommands()
            .filter(|child| !child.is_hide_set())
            .map(summary)
            .collect(),
        positionals,
        options,
    };
    let json = serde_json::to_string(&report).expect("help serializes");
    pnpm_diagnostics::println!("{json}");
}

fn summary(command: &Command) -> Summary<'_> {
    Summary {
        name: command.get_name(),
        aliases: command.get_visible_aliases().collect(),
        description: command
            .get_about()
            .map(ToString::to_string)
            .unwrap_or_default(),
    }
}

fn option(arg: &Arg) -> OptionHelp {
    let longs = arg.get_long_and_visible_aliases().unwrap_or_default();
    let shorts = arg.get_short_and_visible_aliases().unwrap_or_default();
    let names = longs
        .into_iter()
        .map(|name| format!("--{name}"))
        .chain(
            shorts
                .into_iter()
                .map(|name| format!("-{name}")),
        )
        .collect();
    OptionHelp { names, requires_equals: arg.is_require_equals_set(), argument: argument(arg) }
}

fn argument(arg: &Arg) -> Argument {
    let range = arg.get_num_args().expect("built arguments have a value range");
    Argument {
        description: arg
            .get_help()
            .map(ToString::to_string)
            .unwrap_or_default(),
        required: arg.is_required_set(),
        min_values: range.min_values(),
        max_values: (range.max_values() != usize::MAX).then_some(range.max_values()),
        allowed_values: visible_possible_values(arg),
    }
}
