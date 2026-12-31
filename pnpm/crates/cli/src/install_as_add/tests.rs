use super::rewrite;
use crate::{
    cli_args::{
        CliArgs,
        add::{
            AddArgs,
            AddRequest,
        },
        cli_command::CliCommand,
    },
    config_overrides::ConfigOverrides,
};
use clap::{
    CommandFactory,
    FromArgMatches,
};
use pnpm_config::Config;
use pnpm_package_manifest::DependencyGroup;
use pretty_assertions::assert_eq;
use std::{
    ffi::OsString,
    path::Path,
};

fn selectors(add: &AddArgs) -> Vec<&str> {
    add.package_names
        .iter()
        .map(AddRequest::selector)
        .collect()
}

fn rewritten(tokens: &[&str]) -> Vec<String> {
    let (_, argv) = crate::prepare_cli_argv(
        tokens
            .iter()
            .map(OsString::from)
            .collect(),
    );
    argv.into_iter()
        .map(OsString::into_string)
        .map(|text| text.expect("test tokens are UTF-8"))
        .collect()
}

fn parse(tokens: &[&str]) -> CliArgs {
    parse_argv(
        tokens
            .iter()
            .map(OsString::from)
            .collect(),
    )
}

fn parse_argv(argv: Vec<OsString>) -> CliArgs {
    let cmd = CliArgs::command();
    let argv = rewrite(&cmd, argv);
    cmd.try_get_matches_from(argv)
        .and_then(|matches| CliArgs::from_arg_matches(&matches))
        .expect("parses after the rewrite")
}

#[test]
fn install_with_a_package_name_becomes_add() {
    for command in ["install", "i"] {
        let argv = rewritten(&["pnpm", command, "valibot"]);
        assert_eq!(argv, ["pnpm", "add", "valibot"], "command: {command}");
    }
}

#[test]
fn install_without_a_package_name_stays_install() {
    assert_eq!(rewritten(&["pnpm", "install"]), ["pnpm", "install"]);
    assert_eq!(
        rewritten(&["pnpm", "install", "--frozen-lockfile"]),
        ["pnpm", "install", "--frozen-lockfile"],
    );
}

#[test]
fn a_value_taking_option_is_not_mistaken_for_a_package_name() {
    assert_eq!(
        rewritten(&["pnpm", "install", "--reporter", "silent"]),
        ["pnpm", "install", "--reporter", "silent"],
    );
}

#[test]
fn install_test_is_left_alone() {
    assert_eq!(rewritten(&["pnpm", "install-test"]), ["pnpm", "install-test"]);
}

#[test]
fn a_package_name_after_the_separator_becomes_add() {
    assert_eq!(
        rewritten(&["pnpm", "install", "--lockfile-only", "--", "valibot"]),
        ["pnpm", "add", "--lockfile-only", "--", "valibot"],
    );
}

#[test]
fn a_trailing_separator_alone_stays_install() {
    assert_eq!(rewritten(&["pnpm", "install", "--"]), ["pnpm", "install", "--"]);
}

#[test]
fn a_recursive_install_with_a_package_name_becomes_add() {
    assert_eq!(
        rewritten(&["pnpm", "recursive", "install", "valibot"]),
        ["pnpm", "--recursive", "add", "valibot"],
    );
}

#[test]
fn the_rewritten_invocation_parses_as_add() {
    let args = parse(&["pnpm", "i", "-D", "valibot", "vitest"]);

    let CliCommand::Add(add) = args.command else {
        panic!("expected add");
    };
    assert_eq!(selectors(&add), ["valibot", "vitest"]);
}

#[test]
fn the_separator_spelling_parses_as_add() {
    let args = parse(&["pnpm", "install", "--", "valibot"]);

    let CliCommand::Add(add) = args.command else {
        panic!("expected add");
    };
    assert_eq!(selectors(&add), ["valibot"]);
}

#[test]
fn install_with_offline_after_the_package_parses_as_add() {
    let (mut overrides, argv) = ConfigOverrides::extract(
        ["pnpm", "install", "valibot", "--offline", "--ignore-scripts"].map(OsString::from),
    );
    let args = parse_argv(argv);
    args.settings.record(&mut overrides);

    let CliCommand::Add(add) = args.command else {
        panic!("expected add");
    };
    assert_eq!(selectors(&add), ["valibot"]);
    assert!(add.scripts.ignore);
    let mut config = Config::default();
    overrides.apply(&mut config, Path::new("/workspace"));
    assert!(config.offline);
}

/// The whole pre-clap pipeline, as `main` runs it.
fn prepare(tokens: &[&str]) -> CliArgs {
    let (cmd, argv) = crate::prepare_cli_argv(
        tokens
            .iter()
            .map(OsString::from)
            .collect(),
    );
    cmd.try_get_matches_from(argv)
        .and_then(|matches| CliArgs::from_arg_matches(&matches))
        .expect("parses after the pre-clap passes")
}

#[test]
fn a_dependency_group_filter_survives_the_rewrite_to_add() {
    for (spelling, prod, dev) in [
        ("--prod", true, false),
        ("--production", true, false),
        ("--prod=false", false, false),
        ("--production=false", false, false),
        ("--dev", false, true),
        ("--dev=false", false, false),
    ] {
        let args = prepare(&["pnpm", "install", spelling, "valibot"]);

        let CliCommand::Add(add) = args.command else {
            panic!("expected add for {spelling}");
        };
        assert_eq!(selectors(&add), ["valibot"], "{spelling}");
        assert_eq!((add.include.prod, add.include.dev), (prod, dev), "{spelling}");
    }
}

/// `-P` and `-D` are `add`'s save-target shorthands, as they are in pnpm,
/// so the long `--prod` / `--dev` must not claim them.
#[test]
fn the_short_spellings_stay_with_the_save_target() {
    let args = prepare(&["pnpm", "install", "-D", "vitest"]);

    let CliCommand::Add(add) = args.command else {
        panic!("expected add");
    };
    assert!(!add.include.dev, "-D is --save-dev on add, not --dev");
    assert_eq!(add.dependency_options.save_target(), Some(vec![DependencyGroup::Dev]));
}

#[test]
fn an_add_option_before_the_command_selects_the_dependency_group() {
    for command in ["install", "i", "add"] {
        for spelling in ["-D", "-d", "--save-dev"] {
            let args = prepare(&["pnpm", spelling, command, "example"]);
            let CliCommand::Add(add) = args.command else {
                panic!("expected add for {spelling} {command}");
            };
            assert_eq!(selectors(&add), ["example"]);
            assert_eq!(add.dependency_options.save_target(), Some(vec![DependencyGroup::Dev]));
        }
    }
}

#[test]
fn an_undeclared_negation_stays_an_error_after_rewriting_install() {
    let (cmd, argv) = crate::prepare_cli_argv(
        ["pnpm", "install", "--no-prod", "example"].map(OsString::from).to_vec(),
    );
    assert_eq!(
        cmd.try_get_matches_from(argv)
            .unwrap_err()
            .kind(),
        clap::error::ErrorKind::UnknownArgument,
    );
}

#[test]
fn unknown_option_before_a_value_reports_install_usage() {
    for unknown in ["--unknown-setting", "--only-projects", "-Z"] {
        let (_, argv) = ConfigOverrides::extract(
            ["pnpm", "install", "--fix-lockfile", unknown, "./example"].map(OsString::from),
        );
        let (cmd, argv) = crate::prepare_cli_argv(argv);
        let error = cmd
            .try_get_matches_from(argv)
            .unwrap_err()
            .to_string();
        assert!(error.contains(&format!("unexpected argument '{unknown}'")), "{error}");
        assert!(error.contains("Usage: pnpm install"), "{error}");
    }
}

#[test]
fn a_separate_setting_value_does_not_become_a_package() {
    for (flag, value) in [
        ("--ignore-scripts", "false"),
        ("--strict-peer-dependencies", "true"),
        ("--link-workspace-packages", "deep"),
    ] {
        let args = rewritten(&["pnpm", "install", flag, value]);
        assert_eq!(args[1], "install");
        assert!(CliArgs::command().try_get_matches_from(args).is_err());
    }
}

#[test]
fn add_only_flags_leave_boolean_named_packages_alone() {
    assert_eq!(
        rewritten(&["pnpm", "install", "--save-exact", "true"]),
        ["pnpm", "add", "--save-exact", "true"],
    );
}
