use super::{
    AddArgs,
    AddDependencyOptions,
    AddError,
    AllowBuildSelector,
    apply_allow_build,
    parse_allow_build_selectors,
    workspace_selectors,
};
use crate::{
    boolean_negations::with_boolean_negations,
    cargo_manifest::CargoDependencyKind,
    cli_args::{
        CliArgs,
        approve_builds::ApprovalStore,
        cli_command::CliCommand,
    },
};
use clap::{
    CommandFactory,
    Parser,
};
use pnpm_config::Config;
use pnpm_package_manifest::DependencyGroup;
use pretty_assertions::assert_eq;
use std::path::Path;

#[test]
fn allow_build_merges_into_config_and_persists_to_workspace_yaml() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut config = Config::default();
    apply_allow_build(&mut config, &["esbuild".to_string()], ApprovalStore::Workspace(dir.path()))
        .expect("allow-build applies");

    assert_eq!(config.allow_builds.get("esbuild"), Some(&true), "enabled for this install");

    let yaml = std::fs::read_to_string(dir.path().join("pnpm-workspace.yaml"))
        .expect("pnpm-workspace.yaml written");
    assert!(
        yaml.contains("permissions:") && yaml.contains("esbuild:\n    build: true"),
        "build permission persisted, got:\n{yaml}",
    );
}

#[test]
fn allow_build_negation_sets_false_in_config_and_workspace_yaml() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut config = Config::default();
    apply_allow_build(&mut config, &["!core-js".to_string()], ApprovalStore::Workspace(dir.path()))
        .expect("allow-build negation applies");

    assert_eq!(config.allow_builds.get("core-js"), Some(&false), "disabled for this install");

    let yaml = std::fs::read_to_string(dir.path().join("pnpm-workspace.yaml"))
        .expect("pnpm-workspace.yaml written");
    assert!(
        yaml.contains("permissions:") && yaml.contains("core-js:\n    build: false"),
        "build permission persisted, got:\n{yaml}",
    );
}

#[test]
fn allow_build_rejects_an_argument_that_names_no_package() {
    for allow_build in [&["!".to_string()][..], &[String::new()][..]] {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut config = Config::default();
        let err = apply_allow_build(&mut config, allow_build, ApprovalStore::Workspace(dir.path()))
            .expect_err("an empty package name is rejected");
        assert_eq!(
            err.code()
                .map(|code| code.to_string())
                .as_deref(),
            Some("ERR_PNPM_ALLOW_BUILD_MISSING_PACKAGE"),
        );
        assert!(config.allow_builds.is_empty());
        assert!(
            !dir.path()
                .join("pnpm-workspace.yaml")
                .exists(),
            "a rejected apply persists nothing",
        );
    }
}

#[test]
fn allow_build_rejects_a_package_the_root_disallows() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut config = Config::default();
    config.allow_builds.insert("esbuild".to_string(), false);

    let err = apply_allow_build(
        &mut config,
        &["esbuild".to_string()],
        ApprovalStore::Workspace(dir.path()),
    )
    .expect_err("disallowed package is rejected");
    assert_eq!(
        err.code()
            .map(|code| code.to_string())
            .as_deref(),
        Some("ERR_PNPM_OVERRIDING_IGNORED_BUILT_DEPENDENCIES"),
    );
    let help = err
        .help()
        .expect("the rejection explains how to allow the build")
        .to_string();
    assert_eq!(
        help,
        "If you are sure you want to allow those dependencies to run installation scripts, \
         set `build: true` for them in permissions. A permissions entry outranks the \
         package's allowBuilds entry.",
    );
    assert!(
        !dir.path()
            .join("pnpm-workspace.yaml")
            .exists(),
        "a rejected apply persists nothing",
    );
}

#[test]
fn allow_build_is_a_noop_when_empty() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut config = Config::default();
    apply_allow_build(&mut config, &[], ApprovalStore::Workspace(dir.path()))
        .expect("empty allow-build is a no-op");
    assert!(config.allow_builds.is_empty());
    assert!(
        !dir.path()
            .join("pnpm-workspace.yaml")
            .exists(),
    );
}

#[test]
fn add_tilde_is_a_save_prefix_shortcut() {
    let args = add_args(&["pacquet", "add", "foo", "--tilde"]);
    assert!(args.save.tilde);
    assert_eq!(args.save.prefix, None);
}

#[test]
fn add_tilde_and_save_prefix_resolve_last_one_wins() {
    let args = add_args(&["pacquet", "add", "foo", "--save-prefix=^", "--tilde"]);
    assert!(args.save.tilde, "--tilde should win when it is last");
    assert_eq!(args.save.prefix, None);

    let args = add_args(&["pacquet", "add", "foo", "--tilde", "--save-prefix=^"]);
    assert!(!args.save.tilde, "--save-prefix should win when it is last");
    assert_eq!(args.save.prefix.as_deref(), Some("^"));

    let args = add_args(&["pacquet", "add", "foo", "--tilde", "--save-prefix="]);
    assert!(!args.save.tilde, "--save-prefix should win when it is last");
    assert_eq!(args.save.prefix.as_deref(), Some(""));
}

#[test]
fn add_short_t_is_rejected_after_parse() {
    let parsed = CliArgs::try_parse_from(["pacquet", "add", "foo", "-T"])
        .expect("the hidden short option parses before validation");
    let err = parsed
        .validate_command_scoped_global_options()
        .expect_err("`add -T` should be rejected after parsing");
    assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument);
    let message = err.to_string();
    assert!(message.contains("-T"), "{message}");
    assert!(message.contains("--save-types"), "{message}");
    assert!(message.contains("--tilde"), "{message}");
}

#[test]
fn add_short_t_is_rejected_inside_a_short_cluster() {
    let parsed = CliArgs::try_parse_from(["pacquet", "add", "foo", "-DT"])
        .expect("the hidden short option parses inside a cluster");
    let CliCommand::Add(add) = &parsed.command else {
        panic!("expected add");
    };
    assert_eq!(add.dependency_options.save_target(), Some(vec![DependencyGroup::Dev]));

    let err = parsed
        .validate_command_scoped_global_options()
        .expect_err("`-T` inside a short cluster should still be rejected");
    assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument);
}

#[test]
fn add_short_t_can_still_be_used_as_a_value_or_selector() {
    let args = add_args(&["pacquet", "add", "foo", "--save-prefix=-T"]);
    assert_eq!(args.save.prefix.as_deref(), Some("-T"));
    assert!(!args.save.hidden_ambiguous_t);

    let args = add_args(&["pacquet", "add", "foo", "--", "-T"]);
    assert_eq!(
        args.package_names
            .iter()
            .map(super::arguments::AddRequest::selector)
            .collect::<Vec<_>>(),
        ["foo", "-T"],
    );
    assert!(!args.save.hidden_ambiguous_t);
}

#[test]
fn a_value_taking_short_keeps_a_trailing_t_in_its_value() {
    let parsed = CliArgs::try_parse_from(["pacquet", "-CT", "add", "foo"])
        .expect("the directory short should take the attached value");
    assert_eq!(parsed.paths.dir, Path::new("T"));
    parsed
        .validate_command_scoped_global_options()
        .expect("the attached value must not trigger the hidden `-T` check");
}

#[test]
fn add_help_lists_only_the_long_options() {
    let mut command = with_boolean_negations(CliArgs::command());
    let add = command.find_subcommand_mut("add").expect("`add` subcommand exists");
    let mut help = Vec::new();
    add.write_long_help(&mut help).expect("render add help");
    let help = String::from_utf8(help).expect("help is valid UTF-8");

    assert!(help.contains("--save-types"), "{help}");
    assert!(help.contains("--tilde"), "{help}");
    assert!(!help.contains("-T, --save-types"), "{help}");
    assert!(!help.contains("-T, --tilde"), "{help}");
}

#[test]
fn dependency_options_to_dependency_groups() {
    use DependencyGroup::{
        Dev,
        Optional,
        Peer,
        Prod,
    };
    let create_list = |opts: AddDependencyOptions| opts.dependency_groups().collect::<Vec<_>>();

    assert_eq!(
        create_list(AddDependencyOptions {
            save_prod: false,
            save_dev: false,
            save_optional: false,
            save_build: false,
            save_tool: false,
            save_peer: false,
            no_save_peer: false,
        }),
        [Prod],
    );

    assert_eq!(
        create_list(AddDependencyOptions {
            save_prod: true,
            save_dev: false,
            save_optional: false,
            save_build: false,
            save_tool: false,
            save_peer: false,
            no_save_peer: false,
        }),
        [Prod],
    );

    assert_eq!(
        create_list(AddDependencyOptions {
            save_prod: false,
            save_dev: true,
            save_optional: false,
            save_build: false,
            save_tool: false,
            save_peer: false,
            no_save_peer: false,
        }),
        [Dev],
    );

    assert_eq!(
        create_list(AddDependencyOptions {
            save_prod: false,
            save_dev: false,
            save_optional: true,
            save_build: false,
            save_tool: false,
            save_peer: false,
            no_save_peer: false,
        }),
        [Optional],
    );

    assert_eq!(
        create_list(AddDependencyOptions {
            save_prod: false,
            save_dev: false,
            save_optional: false,
            save_build: false,
            save_tool: false,
            save_peer: true,
            no_save_peer: false,
        }),
        [Dev, Peer],
    );

    assert_eq!(
        create_list(AddDependencyOptions {
            save_prod: true,
            save_dev: false,
            save_optional: false,
            save_build: false,
            save_tool: false,
            save_peer: true,
            no_save_peer: false,
        }),
        [Prod, Peer],
    );

    assert_eq!(
        create_list(AddDependencyOptions {
            save_prod: false,
            save_dev: true,
            save_optional: false,
            save_build: false,
            save_tool: false,
            save_peer: true,
            no_save_peer: false,
        }),
        [Dev, Peer],
    );

    assert_eq!(
        create_list(AddDependencyOptions {
            save_prod: false,
            save_dev: false,
            save_optional: true,
            save_build: false,
            save_tool: false,
            save_peer: true,
            no_save_peer: false,
        }),
        [Optional, Peer],
    );
}

#[test]
fn save_tool_saves_to_dev_dependencies() {
    use DependencyGroup::Dev;
    let save_tool = AddDependencyOptions {
        save_prod: false,
        save_dev: false,
        save_optional: false,
        save_build: false,
        save_tool: true,
        save_peer: false,
        no_save_peer: false,
    };
    assert_eq!(save_tool.save_target(), Some(vec![Dev]));
    assert_eq!(save_tool.with_save_peer_setting(true).save_target(), Some(vec![Dev]));
}

#[test]
fn save_build_selects_only_the_cargo_build_table() {
    let options = AddDependencyOptions {
        save_prod: false,
        save_dev: false,
        save_optional: false,
        save_build: true,
        save_tool: false,
        save_peer: false,
        no_save_peer: false,
    };

    assert_eq!(options.cargo_dependency_kind(false).unwrap(), CargoDependencyKind::Build);
    assert_eq!(options.dependency_groups().collect::<Vec<_>>(), []);
}

#[test]
fn save_build_rejects_mixed_packages_and_conflicting_cargo_targets() {
    let save_build = AddDependencyOptions {
        save_prod: false,
        save_dev: false,
        save_optional: false,
        save_build: true,
        save_tool: false,
        save_peer: false,
        no_save_peer: false,
    };
    assert!(save_build.cargo_dependency_kind(true).is_err());

    for options in [
        AddDependencyOptions { save_prod: true, ..save_build.clone() },
        AddDependencyOptions { save_dev: true, ..save_build },
    ] {
        assert!(options.cargo_dependency_kind(false).is_err());
    }
}

fn workspace_packages(names: &[&str]) -> pnpm_resolving_resolver_base::WorkspacePackages {
    names
        .iter()
        .map(|name| (name.to_string(), std::collections::BTreeMap::default()))
        .collect()
}

#[test]
fn workspace_selectors_request_the_workspace_copy_of_each_package() {
    let packages = workspace_packages(&["foo", "@scope/bar", "baz"]);
    let selectors = ["foo", "@scope/bar@^1.0.0", "baz@workspace:~"].map(str::to_string);

    let rewritten = workspace_selectors(&selectors, &packages).expect("every selector rewrites");

    assert_eq!(rewritten, ["foo@workspace:*", "@scope/bar@workspace:^1.0.0", "baz@workspace:~"]);
}

#[test]
fn workspace_selectors_reject_a_package_outside_the_workspace() {
    let packages = workspace_packages(&["foo"]);

    let err = workspace_selectors(&["foo".to_string(), "bar@1".to_string()], &packages)
        .expect_err("bar is not in the workspace");

    assert!(matches!(&err, AddError::WorkspacePackageNotFound { name } if name == "bar"), "{err}");
}

#[test]
fn workspace_selectors_reject_a_selector_without_a_package_name() {
    let packages = workspace_packages(&["foo"]);

    let err = workspace_selectors(&["./local-dir".to_string()], &packages)
        .expect_err("a path carries no package name");

    assert!(
        matches!(&err, AddError::NoPkgNameInSpec { selector } if selector == "./local-dir"),
        "{err}",
    );
}

fn add_args(argv: &[&str]) -> AddArgs {
    match CliArgs::try_parse_from(argv).expect("parses").command {
        CliCommand::Add(add) => add,
        other => panic!("expected add, got {other:?}"),
    }
}

/// `--prod` and `--dev` filter what the install materializes, the way
/// they do on `install`. They do not move the save target, which stays
/// with the `--save-*` flags.
#[test]
fn the_dependency_group_filter_narrows_what_the_install_materializes() {
    let config = Config::default();
    for (spelling, expected) in [
        (&[][..], &[DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional][..]),
        (&["--prod"][..], &[DependencyGroup::Prod, DependencyGroup::Optional][..]),
        (&["--production"][..], &[DependencyGroup::Prod, DependencyGroup::Optional][..]),
        (&["--dev"][..], &[DependencyGroup::Dev, DependencyGroup::Optional][..]),
    ] {
        let argv: Vec<&str> = ["pacquet", "add", "foo"]
            .into_iter()
            .chain(spelling.iter().copied())
            .collect();
        let args = add_args(&argv);
        assert_eq!(args.included_groups(&config), expected, "{spelling:?}");
        assert_eq!(args.dependency_options.save_target(), None, "{spelling:?}");
    }
}

#[test]
fn the_dependency_group_filter_honors_the_optional_setting() {
    let args = add_args(&["pacquet", "add", "foo", "--no-optional"]);
    let mut config = Config::default();
    args.apply_cli_config(&mut config);

    assert_eq!(args.included_groups(&config), [DependencyGroup::Prod, DependencyGroup::Dev]);
}

fn parsed_allow_build(values: &[&str]) -> Vec<(String, bool)> {
    let values: Vec<String> = values
        .iter()
        .map(ToString::to_string)
        .collect();
    parse_allow_build_selectors(&values)
        .expect("selectors parse")
        .into_iter()
        .map(|AllowBuildSelector { name, allowed }| (name.to_string(), allowed))
        .collect()
}

#[test]
fn allow_build_splits_a_comma_separated_list_of_packages() {
    assert_eq!(
        parsed_allow_build(&["esbuild,!@scope/core-js@1.0.0", "sharp"]),
        [
            ("esbuild".to_string(), true),
            ("@scope/core-js@1.0.0".to_string(), false),
            ("sharp".to_string(), true),
        ],
    );
}

#[test]
fn allow_build_splits_a_list_with_crate_rules() {
    assert_eq!(
        parsed_allow_build(&["crate:cargo-nextest,esbuild,!crate:fake_tool,fake-tool@crate:1.0.0"]),
        [
            ("crate:cargo-nextest".to_string(), true),
            ("esbuild".to_string(), true),
            ("crate:fake_tool".to_string(), false),
            ("fake-tool@crate:1.0.0".to_string(), true),
        ],
    );
}

#[test]
fn allow_build_rejects_a_rule_that_allow_builds_rejects() {
    for value in ["crate:fake-tool@1.0.0", "!crate:", "foo@1.0.0 || bar"] {
        let err = parse_allow_build_selectors(&[value.to_string()])
            .expect_err("an invalid rule is rejected before it is saved");
        assert!(
            matches!(err, super::allow_build::AllowBuildError::InvalidRule(_)),
            "{value}: {err:?}",
        );
    }
}

#[test]
fn allow_build_keeps_a_value_with_a_url_key_whole() {
    for value in [
        "!foo@git+https://example.com/org/repo,variant.git",
        "foo@https://example.com/foo.tgz?a=1,2",
        "esbuild,foo@git+ssh://git@example.com/org/foo.git",
        "foo@git+ssh://git@example.com/org/foo.git#a,b",
        "foo@file:./dir,with,comma",
        "foo@link:../a,b",
        "foo@npm:other@1,sharp",
        "esbuild,local@file:./packages/local",
    ] {
        let (name, _) = parsed_allow_build(&[value])
            .into_iter()
            .next()
            .expect("one selector");
        assert_eq!(name, value.trim_start_matches('!'), "{value} must stay one selector");
    }
}

#[test]
fn allow_build_rejects_an_empty_item_in_a_comma_separated_list() {
    let err = parse_allow_build_selectors(&["esbuild,".to_string()])
        .expect_err("an empty list item is rejected");
    assert!(matches!(err, super::allow_build::AllowBuildError::MissingPackage));
}
