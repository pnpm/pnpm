use super::{
    super::ConfigOverrides,
    argv,
};
use pnpm_config::Config;

#[test]
fn camel_case_dotted_settings_validate_values_like_kebab_case() {
    for flag in [
        "--config.trustPolicy=typo",
        "--config.shamefullyHoist=yes",
        "--config.childConcurrency=lots",
        "--config.linkWorkspacePackages=shallow",
    ] {
        assert!(
            ConfigOverrides::try_extract(argv(["pacquet", "install", flag])).is_err(),
            "{flag}",
        );
    }

    let (overrides, remaining) = ConfigOverrides::extract(argv([
        "pacquet",
        "install",
        "--config.trustPolicy=no-downgrade",
        "--config.shamefullyHoist=true",
        "--config.childConcurrency=3",
        "--config.linkWorkspacePackages=deep",
    ]));
    assert_eq!(remaining, argv(["pacquet", "install"]));

    let root = tempfile::tempdir().unwrap();
    let mut config = Config { cli: overrides.cli_layer(None), ..Config::default() }
        .current::<crate::no_env_host::NoEnv>(root.path())
        .unwrap();
    overrides.apply(&mut config, root.path());
    assert_eq!(config.trust_policy, pnpm_config::TrustPolicy::NoDowngrade);
    assert!(config.shamefully_hoist);
    assert_eq!(config.child_concurrency, 3);
    assert_eq!(config.link_workspace_packages, pnpm_config::LinkWorkspacePackages::Deep);
}

/// The config crate reads these through `setting_values`.
#[test]
fn dotted_exclude_prune_settings_reach_setting_values() {
    let (overrides, remaining) = ConfigOverrides::extract(argv([
        "pacquet",
        "install",
        "--config.minimum-release-age-exclude-prune=true",
        "--config.trustPolicyExcludePrune=true",
    ]));
    assert_eq!(remaining, argv(["pacquet", "install"]));

    let setting_values = overrides.cli_layer(None).setting_values;
    assert_eq!(
        setting_values.get("minimum-release-age-exclude-prune").map(String::as_str),
        Some("true"),
    );
    assert_eq!(setting_values.get("trust-policy-exclude-prune").map(String::as_str), Some("true"));
}

#[test]
fn nested_overrides_require_a_known_field() {
    let (overrides, _) =
        ConfigOverrides::extract(argv(["pnpm", "install", "--config.skills.gitignore=false"]));
    let (flat, _) =
        ConfigOverrides::extract(argv(["pnpm", "install", "--config.skills-gitignore=false"]));
    let settings = overrides.cli_layer(None).setting_values;
    assert_eq!(flat.cli_layer(None).setting_values, settings);
    assert_eq!(settings.get("skills-gitignore").map(String::as_str), Some("false"));
    assert!(
        ConfigOverrides::try_extract(argv(["pnpm", "install", "--config.skills.typo=false",]))
            .is_err(),
    );
}

#[test]
fn settings_on_both_sides_of_the_command_keep_their_order() {
    for (first, last, expected) in [
        ("--no-ignore-scripts", "--ignore-scripts", true),
        ("--ignore-scripts", "--no-ignore-scripts", false),
    ] {
        let overrides =
            super::parsed_overrides(argv(["pnpm", first, "dlx", last, "example", first]));
        assert_eq!(overrides.ignore_scripts, Some(expected));
    }
    let overrides = super::parsed_overrides(argv([
        "pnpm",
        "--hoist-pattern=one",
        "config",
        "get",
        "hoist-pattern",
        "--hoist-pattern",
        "two",
    ]));
    assert_eq!(overrides.hoist_pattern.unwrap(), ["one", "two"]);
}

#[test]
fn build_host_permission_flags_have_no_effect() {
    for flag in ["--unsafe-perm", "--unsafe-perm=true", "--no-unsafe-perm", "--unsafe-perm=false"] {
        let overrides = super::parsed_overrides(argv(["pnpm", "install", "--unsafe-perm", flag]));
        assert!(overrides.settings.is_empty(), "{flag}");
        assert!(overrides.cli_layer(None).npmrc_tokens.is_empty(), "{flag}");
    }
}

#[test]
fn repeated_scalar_settings_use_the_last_value() {
    for args in [
        ["pnpm", "--cache-dir=default", "install", "--cache-dir=custom"],
        ["pnpm", "install", "--cache-dir=default", "--cache-dir=custom"],
        ["pnpm", "--cache-dir=default", "--cache-dir=custom", "install"],
    ] {
        let overrides = super::parsed_overrides(argv(args));
        assert_eq!(overrides.unported.get("cache-dir").map(String::as_str), Some("custom"));
    }
}

#[test]
fn dotted_and_dedicated_settings_follow_argv_order() {
    let overrides = super::parsed_overrides(argv([
        "pnpm",
        "--hoist-pattern=one",
        "--no-ignore-scripts",
        "install",
        "--config.hoistPattern=two",
        "--config.ignore-scripts=true",
        "--hoist-pattern",
        "three",
    ]));
    assert_eq!(overrides.ignore_scripts, Some(true));
    assert_eq!(overrides.hoist_pattern.unwrap(), ["one", "two", "three"]);
}

#[test]
fn mixed_settings_leave_trailing_script_arguments_intact() {
    let (_, remaining) = ConfigOverrides::extract(argv([
        "pnpm",
        "--config.ignore-scripts=false",
        "install-test",
        "sentinel",
        "--ignore-scripts",
    ]));
    assert_eq!(remaining, argv(["pnpm", "install-test", "sentinel", "--ignore-scripts"]));
}

#[test]
fn completion_accepts_a_setting_after_the_shell() {
    let (_, remaining) =
        ConfigOverrides::extract(argv(["pnpm", "completion", "bash", "--config.color=never"]));
    assert_eq!(remaining, argv(["pnpm", "completion", "bash"]));
}
