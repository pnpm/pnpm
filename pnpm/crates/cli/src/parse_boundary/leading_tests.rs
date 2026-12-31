use super::relocate_command_options;
use crate::cli_args::CliArgs;
use clap::{
    CommandFactory,
    FromArgMatches,
};
use pretty_assertions::assert_eq;
use std::ffi::OsString;

fn relocate(tokens: &[&str]) -> Vec<String> {
    relocate_command_options(
        tokens
            .iter()
            .map(OsString::from)
            .collect(),
    )
    .into_iter()
    .map(OsString::into_string)
    .map(|text| text.expect("test tokens are UTF-8"))
    .collect()
}

fn parse(tokens: &[&str]) -> CliArgs {
    try_parse(tokens).expect("parses after relocation")
}

fn try_parse(tokens: &[&str]) -> Result<CliArgs, clap::Error> {
    let argv = relocate_command_options(
        tokens
            .iter()
            .map(OsString::from)
            .collect(),
    );
    CliArgs::command()
        .try_get_matches_from(argv)
        .and_then(|matches| CliArgs::from_arg_matches(&matches))
}

#[test]
fn subcommand_flags_before_the_subcommand_move_after_it() {
    assert_eq!(
        relocate(&[
            "pnpm",
            "--ignore-scripts",
            "--force",
            "--filter=pnpm",
            "--prod",
            "deploy",
            "temp-deploy",
        ]),
        ["pnpm", "--ignore-scripts", "--filter=pnpm", "deploy", "--force", "--prod", "temp-deploy",],
        "subcommand flags move after `deploy` in order; the global --filter stays put",
    );
}

#[test]
fn relocated_deploy_invocation_parses_with_the_flags_applied() {
    let args = parse(&[
        "pnpm",
        "--ignore-scripts",
        "--force",
        "--filter=pnpm",
        "--prod",
        "deploy",
        "temp-deploy",
    ]);
    assert_eq!(args.workspace.selection.filter, ["pnpm"]);
    let crate::cli_args::cli_command::CliCommand::Deploy(deploy) = args.command else {
        panic!("expected deploy");
    };
    assert!(deploy.install_args.materialization.force);
    assert!(args.settings.ignore_scripts);
    assert_eq!(deploy.target_dirs, [std::path::PathBuf::from("temp-deploy")]);
}

#[test]
fn top_level_options_stay_in_place() {
    let argv = ["pnpm", "-C", "project", "--reporter", "ndjson", "install"];
    assert_eq!(relocate(&argv), argv, "every token is top-level grammar already");
}

#[test]
fn value_consuming_subcommand_option_moves_with_its_value() {
    assert_eq!(
        relocate(&["pnpm", "--tag", "next-11", "publish"]),
        ["pnpm", "publish", "--tag", "next-11"],
    );
}

#[test]
fn inline_value_moves_as_one_token() {
    assert_eq!(
        relocate(&["pnpm", "--node-linker=hoisted", "install"]),
        ["pnpm", "install", "--node-linker=hoisted"],
    );
}

#[test]
fn explicit_negative_flags_move_with_the_command() {
    assert_eq!(
        relocate(&["pnpm", "--no-frozen-lockfile", "install"]),
        ["pnpm", "install", "--no-frozen-lockfile"],
    );
}

#[test]
fn short_subcommand_flag_moves() {
    assert_eq!(relocate(&["pnpm", "-P", "install"]), ["pnpm", "install", "-P"]);
}

#[test]
fn mixed_short_cluster_moves_with_its_value() {
    assert_eq!(
        relocate(&["pnpm", "-rt", "linux-x64", "pack-app"]),
        ["pnpm", "-r", "pack-app", "-t", "linux-x64"],
    );
    assert_eq!(
        relocate(&["pnpm", "-rtlinux-x64", "pack-app"]),
        ["pnpm", "-r", "pack-app", "-tlinux-x64"],
    );
}

#[test]
fn relocated_mixed_short_cluster_parses_with_both_options_applied() {
    let args = parse(&["pnpm", "-rt", "linux-x64", "pack-app"]);
    assert!(args.workspace.recursive);
    let crate::cli_args::cli_command::CliCommand::PackApp(pack_app) = args.command else {
        panic!("expected pack-app");
    };
    assert_eq!(pack_app.target, ["linux-x64"]);
}

#[test]
fn short_with_conflicting_arity_moves_with_the_value_its_command_reads() {
    assert_eq!(
        relocate(&["pnpm", "-o", "dist", "pack-app"]),
        ["pnpm", "pack-app", "-o", "dist"],
        "`add -o` takes no value, but `pack-app -o` does",
    );
    let crate::cli_args::cli_command::CliCommand::Patch(patch) =
        parse(&["pnpm", "-d", "dir", "patch", "foo"]).command
    else {
        panic!("expected patch");
    };
    assert_eq!(patch.edit_dir.as_deref(), Some(std::path::Path::new("dir")));
}

#[test]
fn short_with_conflicting_arity_takes_a_command_name_as_its_value() {
    assert_eq!(
        relocate(&["pnpm", "-d", "store", "patch", "foo"]),
        ["pnpm", "patch", "-d", "store", "foo"],
        "`store` does not declare -d, so `patch -d` reads `store` as its value",
    );
    assert_eq!(
        relocate(&["pnpm", "-d", "add", "foo"]),
        ["pnpm", "add", "-d", "foo"],
        "`add` declares -d, so the boolean reading stands",
    );
}

#[test]
fn moved_option_never_takes_the_subcommand_as_its_value() {
    assert_eq!(
        relocate(&["pnpm", "-o", "pack-app", "target"]),
        ["pnpm", "pack-app", "-o", "target"],
    );
}

#[test]
fn short_with_conflicting_arity_before_a_script_stays_put() {
    let argv = ["pnpm", "-o", "dist", "build"];
    assert_eq!(relocate(&argv), argv);
}

#[test]
fn global_short_cluster_stays_in_place() {
    let argv = ["pnpm", "-rC", "project", "install"];
    assert_eq!(relocate(&argv), argv, "every short in the cluster is top-level grammar already");
}

#[test]
fn subcommand_alias_is_recognized() {
    assert_eq!(relocate(&["pnpm", "--prod", "i"]), ["pnpm", "i", "--prod"]);
}

#[test]
fn unknown_options_before_a_subcommand_stay_in_place() {
    for argv in [
        ["pnpm", "-z", "exec", "echo"],
        ["pnpm", "--zzz", "exec", "echo"],
        ["pnpm", "-rz", "exec", "echo"],
        ["pnpm", "-zP", "exec", "echo"],
    ] {
        assert_eq!(
            relocate(&argv),
            argv,
            "an option no grammar defines must reach clap as a top-level error, not as exec's command",
        );
        assert!(
            try_parse(&argv).is_err(),
            "clap must reject the unknown option instead of exec running it: {argv:?}",
        );
    }
}

#[test]
fn options_another_command_owns_stay_in_place() {
    for argv in [
        ["pnpm", "-P", "exec", "echo"],
        ["pnpm", "-rP", "exec", "echo"],
        ["pnpm", "--node-linker=hoisted", "exec", "echo"],
    ] {
        assert_eq!(
            relocate(&argv),
            argv,
            "`exec` does not declare the option, so it must not travel into its command vector",
        );
        assert!(
            try_parse(&argv).is_err(),
            "clap must reject the option `exec` does not declare: {argv:?}",
        );
    }
    let argv = ["pnpm", "--tag", "next-11", "exec", "echo"];
    assert_eq!(relocate(&argv), argv, "a value-taking option of another command stays whole");
    assert!(try_parse(&argv).is_err(), "clap must reject --tag against exec");
}

#[test]
fn external_command_argv_is_untouched() {
    let argv = ["pnpm", "--prod", "some-script"];
    assert_eq!(relocate(&argv), argv, "not a subcommand → script argv must not be reshaped");
}

#[test]
fn double_dash_terminator_stops_relocation() {
    let argv = ["pnpm", "--prod", "--", "install"];
    assert_eq!(relocate(&argv), argv);
}

#[test]
fn argv_without_subcommand_flags_is_untouched() {
    let argv = ["pnpm", "install", "--frozen-lockfile"];
    assert_eq!(relocate(&argv), argv);
}

#[test]
fn command_options_do_not_change_script_arguments() {
    assert_eq!(
        relocate(&["pnpm", "--shell-mode", "exec", "echo", "--prod", "--", "-D"]),
        ["pnpm", "exec", "--shell-mode", "echo", "--prod", "--", "-D"],
    );
}

#[test]
fn mixed_shorts_preserve_global_option_order() {
    let args = parse(&["pnpm", "-rD", "--no-recursive", "add", "example"]);
    assert!(!args.workspace.recursive);
    assert!(args.workspace.no_recursive_from_command_line);
    assert_eq!(
        relocate(&["pnpm", "-DC", "project", "add", "example"]),
        ["pnpm", "-C", "project", "add", "-D", "example"],
    );
}

#[test]
fn command_options_can_take_values_that_look_like_flags_or_commands() {
    for dir in ["t", "dist"] {
        let output = format!("-o{dir}");
        assert_eq!(
            relocate(&["pnpm", &output, "pack-app", "app.cjs"]),
            ["pnpm", "pack-app", &output, "app.cjs"],
        );
    }
    assert_eq!(
        relocate(&["pnpm", "--tag", "publish", "publish"]),
        ["pnpm", "publish", "--tag", "publish"],
    );
}

#[cfg(unix)]
#[test]
fn patch_accepts_a_non_utf8_path_attached_to_a_leading_short() {
    use std::os::unix::ffi::OsStringExt;
    let path = OsString::from_vec(vec![b'-', b'd', 0xff]);
    let argv = vec!["pnpm".into(), path.clone(), "patch".into(), "example".into()];
    assert_eq!(
        relocate_command_options(argv),
        vec![OsString::from("pnpm"), "patch".into(), path, "example".into()],
    );
}
