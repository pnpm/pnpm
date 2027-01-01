use super::{
    inject_alias_subcommand,
    parse_cli_args,
    prepare_cli_argv,
};
use pnpm_package_manager::rayon_pool_size;
use std::ffi::OsString;

fn argv(parts: &[&str]) -> Vec<OsString> {
    parts
        .iter()
        .map(OsString::from)
        .collect()
}

#[test]
fn pnpx_and_pnx_inject_dlx_after_the_program_name() {
    for alias in ["pnpx", "pnx"] {
        let result = inject_alias_subcommand(Some(alias), argv(&[alias, "create-vite", "app"]));
        assert_eq!(result, argv(&[alias, "dlx", "create-vite", "app"]));
    }
}

#[test]
fn pnpm_pn_and_pacquet_names_are_left_untouched() {
    for name in ["pnpm", "pn", "pacquet", "PNPX-not-exact"] {
        let original = argv(&[name, "install"]);
        assert_eq!(inject_alias_subcommand(Some(name), original.clone()), original);
    }
}

#[test]
fn an_unknown_executable_name_is_left_untouched() {
    let original = argv(&["whatever", "install"]);
    assert_eq!(inject_alias_subcommand(None, original.clone()), original);
}

fn recursive_from_command_line(parts: &[&str]) -> bool {
    let (command, argv) = prepare_cli_argv(argv(parts));
    parse_cli_args(command, &argv).expect("argv should parse").workspace.recursive_from_command_line
}

#[test]
fn an_explicit_recursive_flag_is_recorded_as_coming_from_the_command_line() {
    assert!(recursive_from_command_line(&["pnpm", "install", "-r"]));
    assert!(recursive_from_command_line(&["pnpm", "--recursive", "install"]));
}

#[test]
fn a_negated_recursive_flag_is_not_recorded_as_coming_from_the_command_line() {
    assert!(!recursive_from_command_line(&["pnpm", "install", "-r", "--no-recursive"]));
    assert!(!recursive_from_command_line(&["pnpm", "install"]));
}

#[test]
fn rayon_pool_is_the_scaled_parallelism_between_4_and_16_threads() {
    let parallelism = [1, 2, 3, 4, 8, 9, 32, 256];
    assert_eq!(parallelism.map(|cores| rayon_pool_size(cores, 2)), [4, 4, 6, 8, 16, 16, 16, 16]);
    assert_eq!(parallelism.map(|cores| rayon_pool_size(cores, 1)), [4, 4, 4, 4, 8, 9, 16, 16]);
}

#[test]
fn help_as_a_script_argument_keeps_its_flags_after_prefix_removal() {
    for args in [
        argv(&["pnpm", "run", "help", "-a", "--all", "--json"]),
        argv(&["pnpm", "pm", "pm", "help", "--json"]),
    ] {
        assert!(!crate::parse_boundary::help_flags::requests_json(&args));
        let (args, _) = crate::pm_prefix::strip_prefix(args);
        let (command, prepared) = prepare_cli_argv(args.clone());
        let (_, prepared) =
            crate::help::prepare(command, prepared).expect("script arguments bypass JSON help");
        assert_eq!(prepared, args);
    }
}

fn parsed_filter_order(parts: &[&str]) -> Vec<pnpm_config::FilterSource> {
    let (command, argv) = prepare_cli_argv(argv(parts));
    parse_cli_args(command, &argv).expect("argv should parse").workspace
        .selection
        .filter_order
}

#[test]
fn filter_order_preserves_positions_across_subcommand_boundary() {
    use pnpm_config::FilterSource::{
        Filter,
        FilterProd,
    };

    assert_eq!(
        parsed_filter_order(&[
            "pnpm",
            "--filter-prod",
            "app...",
            "run",
            "--filter",
            "!lib-a",
            "check"
        ]),
        vec![FilterProd, Filter],
    );
    assert_eq!(
        parsed_filter_order(&["pnpm", "--filter-prod=app...", "list", "--filter=!lib"]),
        vec![FilterProd, Filter],
    );
    assert_eq!(
        parsed_filter_order(&[
            "pnpm",
            "-F",
            "!{packages/*}",
            "run",
            "--filter-prod",
            "app...",
            "check"
        ]),
        vec![Filter, FilterProd],
    );
    assert_eq!(
        parsed_filter_order(&[
            "pnpm",
            "--dir=--filter",
            "--filter-prod",
            "app...",
            "run",
            "-rF",
            "!lib-a",
            "check",
        ]),
        vec![FilterProd, Filter],
    );
    assert_eq!(
        parsed_filter_order(&["pnpm", "-CF", "--filter-prod", "app...", "list", "-rF!lib-a"]),
        vec![FilterProd, Filter],
    );
    assert_eq!(
        parsed_filter_order(&[
            "pnpm",
            "-rF!{packages/*}",
            "run",
            "--filter-prod",
            "app...",
            "check"
        ]),
        vec![Filter, FilterProd],
    );
    assert_eq!(
        parsed_filter_order(&[
            "pnpm",
            "--filter-prod",
            "app...",
            "run",
            "check",
            "--filter",
            "!lib-a"
        ]),
        vec![FilterProd],
    );
}

mod docs_error_codes;
