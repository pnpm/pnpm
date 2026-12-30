use super::ConfigOverrides;
use pnpm_config::{
    ColorMode,
    Config,
    LinkWorkspacePackages,
    PackageImportMethod,
    RemoteSideEffectsCacheSettings,
    SaveWorkspaceProtocol,
};
use pretty_assertions::assert_eq;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::Path,
};

fn argv<Items: IntoIterator<Item = &'static str>>(items: Items) -> Vec<OsString> {
    items
        .into_iter()
        .map(OsString::from)
        .collect()
}

/// `config` after [`Config::current`] would have applied the command line's
/// registry routes, and the CLI its own overrides.
pub(super) fn config_with_cli_registries(overrides: &ConfigOverrides, config: Config) -> Config {
    let mut config = Config { cli: overrides.cli_layer(None), ..config };
    config.apply_cli_registries();
    overrides.apply(&mut config, Path::new("/workspace"));
    config
}

#[test]
fn extract_separates_config_tokens_from_argv() {
    let (overrides, remaining) = ConfigOverrides::extract(argv([
        "pacquet",
        "--config.registry=https://example.test/",
        "install",
        "--frozen-lockfile",
    ]));
    assert_eq!(remaining, argv(["pacquet", "install", "--frozen-lockfile"]));
    let config = config_with_cli_registries(&overrides, Config::default());
    assert_eq!(config.registry, "https://example.test/");
    assert_eq!(config.package_manager_bootstrap.registry, "https://example.test/");
    assert_eq!(
        config.registries_by_scope.get("default").map(String::as_str),
        Some("https://example.test/"),
    );
    assert_eq!(
        config.package_manager_bootstrap.registries.get("default").map(String::as_str),
        Some("https://example.test/"),
    );
}

#[test]
fn extract_reads_the_login_scope() {
    let (overrides, remaining) =
        ConfigOverrides::extract(argv(["pacquet", "--config.scope=@my-org", "login"]));
    assert_eq!(remaining, argv(["pacquet", "login"]));
    let mut config = Config::default();
    overrides.apply(&mut config, Path::new("/workspace"));
    assert_eq!(config.scope.as_deref(), Some("@my-org"));
}

#[test]
fn extract_applies_progress_override() {
    let (overrides, remaining) =
        ConfigOverrides::extract(argv(["pacquet", "--config.progress=false", "install"]));
    assert_eq!(remaining, argv(["pacquet", "install"]));
    let mut config = Config::default();
    assert!(config.progress);
    overrides.apply(&mut config, Path::new("/workspace"));
    assert!(!config.progress);
}

#[test]
fn extract_leaves_config_tokens_after_the_separator_for_the_child() {
    let (overrides, remaining) = ConfigOverrides::extract(argv([
        "pacquet",
        "run",
        "build",
        "--",
        "--pm-on-fail=ignore",
        "--config.registry=https://example.test/",
    ]));

    // Past `--` the tokens are the script's arguments, not pnpm's settings.
    assert_eq!(
        remaining,
        argv([
            "pacquet",
            "run",
            "build",
            "--",
            "--pm-on-fail=ignore",
            "--config.registry=https://example.test/",
        ]),
    );
    let config = config_with_cli_registries(&overrides, Config::default());
    assert_eq!(config.pm_on_fail, None);
    assert_eq!(config.registry, Config::default().registry);
}

#[test]
fn npmrc_tokens_keep_the_setting_tokens_before_the_separator() {
    let (overrides, _) = ConfigOverrides::extract(argv([
        "pacquet",
        "--config.lockfileDir=..",
        "--config.ignore-scripts=true",
        "--config.store-dir=/store",
        "run",
        "build",
        "--",
        "--config.registry=https://example.test/",
    ]));

    assert_eq!(
        overrides.cli_layer(None).npmrc_tokens,
        [
            ("lockfileDir".to_owned(), "..".to_owned()),
            ("ignore-scripts".to_owned(), "true".to_owned()),
            ("store-dir".to_owned(), "/store".to_owned()),
        ],
    );
}

#[test]
fn registry_cli_override_normalizes_and_sets_every_registry_slot() {
    let mut config = Config::default();
    // No trailing slash on the input; it is normalized on the way in.
    config.apply_registry_override("https://cli.example");
    assert_eq!(config.registry, "https://cli.example/");
    assert_eq!(
        config.registries_by_scope.get("default").map(String::as_str),
        Some("https://cli.example/"),
    );
    assert_eq!(config.package_manager_bootstrap.registry, "https://cli.example/");
    assert_eq!(
        config.package_manager_bootstrap.registries.get("default").map(String::as_str),
        Some("https://cli.example/"),
    );
}

#[test]
fn registry_flag_outranks_a_config_registry_token() {
    let (overrides, _) =
        ConfigOverrides::extract(argv(["pacquet", "--config.registry=https://config.example/"]));
    assert_eq!(
        overrides
            .cli_layer(Some("https://flag.example"))
            .registry
            .as_deref(),
        Some("https://flag.example/"),
    );
    assert_eq!(overrides.cli_layer(None).registry.as_deref(), Some("https://config.example/"));
}

#[test]
fn extract_applies_scoped_registry_overrides() {
    let (overrides, remaining) = ConfigOverrides::extract(argv([
        "pacquet",
        "--config.@private:registry=https://private.example/npm",
        "install",
    ]));
    assert_eq!(remaining, argv(["pacquet", "install"]));
    let config = config_with_cli_registries(&overrides, Config::default());
    assert_eq!(
        config.registries_by_scope.get("@private").map(String::as_str),
        Some("https://private.example/npm/"),
    );
    assert_eq!(
        config.package_manager_bootstrap.registries.get("@private").map(String::as_str),
        Some("https://private.example/npm/"),
    );
}

#[test]
fn scoped_registry_override_wins_over_existing_config() {
    let (overrides, _) =
        ConfigOverrides::extract(argv(["--config.@private:registry=https://cli.example/npm/"]));
    let mut config = Config::default();
    config.registries_by_scope.insert(
        "@private".to_string(),
        "https://workspace.example/npm/".to_string(),
    );
    config.package_manager_bootstrap.registries.insert(
        "@private".to_string(),
        "https://json-env.example/npm/".to_string(),
    );
    let config = config_with_cli_registries(&overrides, config);
    assert_eq!(
        config.registries_by_scope.get("@private").map(String::as_str),
        Some("https://cli.example/npm/"),
    );
    assert_eq!(
        config.package_manager_bootstrap.registries.get("@private").map(String::as_str),
        Some("https://cli.example/npm/"),
    );
}

#[test]
fn inline_registry_ca_reaches_the_tls_layer() {
    let (overrides, _) = ConfigOverrides::extract(argv([
        "pnpm",
        "install",
        "--config.//registry.example/:ca=example-ca",
    ]));
    assert_eq!(
        overrides.cli_layer(None).npmrc_tokens,
        vec![("//registry.example/:ca".to_owned(), "example-ca".to_owned())],
    );
}

#[test]
fn unknown_and_malformed_settings_are_rejected_without_printing_values() {
    for flag in [
        "--config.unknown-key=secret",
        "--config.//demo:secret@registry.example/:typo=value",
        "--config.registry",
        "--config.=secret",
    ] {
        let error = ConfigOverrides::try_extract(argv(["pnpm", "clean", flag])).unwrap_err();
        assert!(!error.to_string().contains("secret"));
    }
}

fn parsed_overrides(args: Vec<OsString>) -> ConfigOverrides {
    let (mut overrides, remaining) = ConfigOverrides::extract(args);
    let (cmd, args) = crate::prepare_cli_argv(remaining);
    let parsed = crate::parse_cli_args(cmd, &args).expect("valid setting flags");
    parsed.settings.record(&mut overrides);
    overrides
}

#[test]
fn extract_applies_the_minimum_release_age_overrides() {
    let (overrides, remaining) = ConfigOverrides::extract(argv([
        "pacquet",
        "--config.minimum-release-age=0",
        "--config.minimum-release-age-ignore-missing-time=false",
        "--config.minimum-release-age-strict=false",
        "add",
        "pnpm",
    ]));
    assert_eq!(remaining, argv(["pacquet", "add", "pnpm"]));
    let mut config = Config::default();
    assert_eq!(config.minimum_release_age, Some(1440));
    assert!(config.minimum_release_age_ignore_missing_time);
    assert_eq!(config.minimum_release_age_strict, None);
    overrides.apply(&mut config, Path::new("/workspace"));
    assert_eq!(config.minimum_release_age, Some(0));
    assert!(!config.minimum_release_age_ignore_missing_time);
    assert_eq!(config.minimum_release_age_strict, Some(false));
    assert!(config.explicit_settings.contains_key("minimumReleaseAge"));
}

#[test]
fn max_sockets_overrides_win_over_the_config_layers_in_either_spelling() {
    let (overrides, remaining) =
        ConfigOverrides::extract(argv(["pacquet", "--config.maxsockets=4", "install"]));
    assert_eq!(remaining, argv(["pacquet", "install"]));
    let mut config = Config { max_sockets: Some(2), ..Config::default() };
    overrides.apply(&mut config, Path::new("/workspace"));
    assert_eq!(config.max_sockets, Some(4));

    let (overrides, _) = ConfigOverrides::extract(argv([
        "pacquet",
        "--config.maxsockets=4",
        "--config.max-sockets=9",
        "install",
    ]));
    let mut config = Config::default();
    overrides.apply(&mut config, Path::new("/workspace"));
    assert_eq!(config.max_sockets, Some(9), "the canonical spelling wins over npm's");

    for argv in [
        argv(["pacquet", "--config.maxsockets=4", "--config.maxSockets=9", "install"]),
        argv(["pacquet", "--config.maxSockets=9", "--config.maxsockets=4", "install"]),
    ] {
        let (overrides, _) = ConfigOverrides::extract(argv);
        let mut config = Config::default();
        overrides.apply(&mut config, Path::new("/workspace"));
        assert_eq!(config.max_sockets, Some(9), "the camelCase canonical spelling wins too");
    }
}

#[test]
fn repeated_minimum_release_age_exclude_overrides_collect_into_a_list() {
    let (overrides, _) = ConfigOverrides::extract(argv([
        "--config.minimum-release-age-exclude=pnpm",
        "--config.minimum-release-age-exclude=@pnpm/exe",
    ]));
    let mut config = Config {
        minimum_release_age_exclude: Some(vec!["from-yaml".to_string()]),
        ..Config::default()
    };
    overrides.apply(&mut config, Path::new("/workspace"));
    assert_eq!(
        config.minimum_release_age_exclude,
        Some(vec!["pnpm".to_string(), "@pnpm/exe".to_string()]),
    );
}

#[test]
fn extract_applies_ignore_scripts_override() {
    let (overrides, remaining) =
        ConfigOverrides::extract(argv(["pacquet", "--config.ignore-scripts=true", "pack"]));
    assert_eq!(remaining, argv(["pacquet", "pack"]));
    let mut config = Config::default();
    assert!(!config.ignore_scripts);
    overrides.apply(&mut config, Path::new("/workspace"));
    assert!(config.ignore_scripts);
    assert_eq!(config.explicit_settings.get("ignoreScripts"), Some(&serde_json::Value::Bool(true)));

    let (overrides, _) =
        ConfigOverrides::extract(argv(["pacquet", "--config.ignore-scripts=false", "pack"]));
    let mut config = Config { ignore_scripts: true, ..Config::default() };
    overrides.apply(&mut config, Path::new("/workspace"));
    assert!(!config.ignore_scripts);
    assert_eq!(
        config.explicit_settings.get("ignoreScripts"),
        Some(&serde_json::Value::Bool(false)),
    );
}

#[test]
fn extract_applies_allow_unused_patches_override() {
    for (flag, expected) in [
        ("--config.allow-unused-patches=true", true),
        ("--config.allow-unused-patches=false", false),
        ("--config.allow-unused-patches=1", true),
        ("--config.allow-unused-patches=0", false),
    ] {
        let (overrides, remaining) = ConfigOverrides::extract(argv(["pacquet", flag, "deploy"]));
        assert_eq!(remaining, argv(["pacquet", "deploy"]));

        let mut config = Config { allow_unused_patches: !expected, ..Config::default() };
        overrides.apply(&mut config, Path::new("/workspace"));
        assert_eq!(config.allow_unused_patches, expected);
        assert_eq!(
            config.explicit_settings.get("allowUnusedPatches"),
            Some(&serde_json::Value::Bool(expected)),
        );
    }
}

#[test]
fn rejects_invalid_allow_unused_patches_values() {
    for flag in ["--config.allow-unused-patches=yes", "--config.allow-unused-patches="] {
        assert!(ConfigOverrides::try_extract(argv(["pacquet", flag, "deploy"])).is_err());
    }
}

#[test]
fn extract_applies_default_parity_overrides() {
    let (overrides, remaining) = ConfigOverrides::extract(argv([
        "pacquet",
        "--config.bail=false",
        "--config.ci=true",
        "--config.color=never",
        "--config.embed-readme=true",
        "--config.ignore-workspace-root-check=true",
        "--config.optional=false",
        "--config.package-lock=false",
        "--config.pending=true",
        "--config.reverse=true",
        "--config.shell-emulator=true",
        "--config.skip-manifest-obfuscation=true",
        "--config.sort=false",
        "install",
    ]));
    assert_eq!(remaining, argv(["pacquet", "install"]));

    let mut config = Config::default();
    overrides.apply(&mut config, Path::new("/workspace"));
    assert!(!config.bail);
    assert!(config.ci);
    assert_eq!(config.color, ColorMode::Never);
    assert!(config.embed_readme);
    assert!(config.ignore_workspace_root_check);
    assert!(!config.optional);
    assert!(!config.package_lock);
    assert!(!config.lockfile);
    assert!(config.pending);
    assert!(config.reverse);
    assert!(config.shell_emulator);
    assert!(config.skip_manifest_obfuscation);
    assert!(!config.sort);
}

#[test]
fn explicit_lockfile_override_wins_over_package_lock() {
    let (overrides, _) = ConfigOverrides::extract(argv([
        "pacquet",
        "--config.package-lock=false",
        "--config.lockfile=true",
        "install",
    ]));
    let mut config = Config::default();
    overrides.apply(&mut config, Path::new("/workspace"));
    assert!(!config.package_lock);
    assert!(config.lockfile);
}

#[test]
fn config_tokens_after_external_command_stay_in_argv() {
    let (overrides, remaining) = ConfigOverrides::extract(argv([
        "pacquet",
        "--config.registry=https://example.test/",
        "--dir",
        "project",
        "commitlint",
        "--config.foo=bar",
    ]));
    let expected = argv(["pacquet", "--dir", "project", "commitlint", "--config.foo=bar"]);
    assert_eq!(remaining, expected);
    let config = config_with_cli_registries(&overrides, Config::default());
    assert_eq!(config.registry, "https://example.test/");
}

#[cfg(unix)]
#[test]
fn non_utf8_token_stops_config_token_extraction() {
    use std::os::unix::ffi::OsStringExt;

    let non_utf8 = OsString::from_vec(vec![0xff]);
    let (overrides, remaining) = ConfigOverrides::extract(vec![
        OsString::from("pacquet"),
        OsString::from("--config.registry=https://example.test/"),
        non_utf8.clone(),
        OsString::from("--config.foo=bar"),
    ]);
    let expected = vec![OsString::from("pacquet"), non_utf8, OsString::from("--config.foo=bar")];
    assert_eq!(remaining, expected);

    let config = config_with_cli_registries(&overrides, Config::default());
    assert_eq!(config.registry, "https://example.test/");
}

#[test]
fn last_value_wins_for_repeated_keys() {
    let (overrides, _) = ConfigOverrides::extract(argv([
        "--config.registry=https://first.test/",
        "--config.registry=https://second.test/",
    ]));
    let config = config_with_cli_registries(&overrides, Config::default());
    assert_eq!(config.registry, "https://second.test/");
    assert_eq!(config.package_manager_bootstrap.registry, "https://second.test/");
}

#[test]
fn dotted_proxy_overrides_apply_to_network_config() {
    let (overrides, _) = ConfigOverrides::extract(argv([
        "pacquet",
        "install",
        "--config.https-proxy=http://proxy.example:8443",
        "--config.http-proxy=http://proxy.example:8080",
        "--config.no-proxy=localhost,127.0.0.1",
    ]));
    let mut config = Config::default();
    config.proxy.https_proxy = Some("http://yaml.example:9443".to_string());
    config.proxy.http_proxy = Some("http://yaml.example:9080".to_string());
    config.package_manager_bootstrap.proxy = config.proxy.clone();
    overrides.apply(&mut config, Path::new("/workspace"));

    assert_eq!(config.proxy.https_proxy.as_deref(), Some("http://proxy.example:8443"));
    assert_eq!(config.proxy.http_proxy.as_deref(), Some("http://proxy.example:8080"));
    assert_eq!(
        config.proxy.no_proxy,
        Some(pnpm_network::NoProxySetting::List(vec![
            "localhost".to_string(),
            "127.0.0.1".to_string(),
        ])),
    );
    assert_eq!(config.package_manager_bootstrap.proxy, config.proxy);
}

#[test]
fn apply_is_a_noop_when_no_overrides_set() {
    let (overrides, _) = ConfigOverrides::extract(argv(["pacquet", "install"]));
    let default_registry = Config::default().registry;
    let config = config_with_cli_registries(&overrides, Config::default());
    assert_eq!(config.registry, default_registry);
}

#[test]
fn link_workspace_packages_accepts_a_keyword_without_consuming_a_package_name() {
    for (flag, expected) in [
        ("--link-workspace-packages", LinkWorkspacePackages::DirectOnly),
        ("--link-workspace-packages=deep", LinkWorkspacePackages::Deep),
        ("--no-link-workspace-packages", LinkWorkspacePackages::Off),
    ] {
        let overrides = parsed_overrides(argv([
            "pnpm",
            "add",
            flag,
            "false",
            "--config.save-workspace-protocol=rolling",
        ]));
        let mut config = Config::default();
        overrides.apply(&mut config, Path::new("/workspace"));
        assert_eq!(config.link_workspace_packages, expected);
        assert_eq!(config.save_workspace_protocol, SaveWorkspaceProtocol::Rolling);
    }
}

#[test]
fn install_keeps_the_trust_lockfile_pair_for_clap() {
    for flag in ["--trust-lockfile", "--no-trust-lockfile"] {
        let (overrides, remaining) = ConfigOverrides::extract(argv(["pacquet", "install", flag]));
        assert_eq!(remaining, argv(["pacquet", "install", flag]));

        let mut config = Config::default();
        overrides.apply(&mut config, Path::new("/workspace"));
        assert_eq!(config.trust_lockfile, Config::default().trust_lockfile, "{flag}");
    }
}

#[test]
fn remove_keeps_the_trust_lockfile_pair_for_clap() {
    for flag in ["--trust-lockfile", "--no-trust-lockfile"] {
        let (overrides, remaining) =
            ConfigOverrides::extract(argv(["pacquet", "remove", "foo", flag]));
        assert_eq!(remaining, argv(["pacquet", "remove", "foo", flag]));

        let mut config = Config::default();
        overrides.apply(&mut config, Path::new("/workspace"));
        assert_eq!(config.trust_lockfile, Config::default().trust_lockfile, "{flag}");
    }
}

#[test]
fn a_value_taking_setting_reads_the_next_argv_token() {
    let overrides =
        parsed_overrides(argv(["pacquet", "--package-import-method", "copy", "install"]));

    let mut config = Config::default();
    overrides.apply(&mut config, Path::new("/workspace"));
    assert_eq!(config.package_import_method, PackageImportMethod::Copy);
}

#[test]
fn a_side_effects_cache_flag_replaces_the_object_form_and_keeps_its_remote_tier() {
    for (flag, declared_gates, expected) in
        [("--no-side-effects-cache", true, false), ("--side-effects-cache", false, true)]
    {
        let overrides = parsed_overrides(argv(["pacquet", "install", flag]));

        let mut config = Config {
            side_effects_cache_read_setting: Some(declared_gates),
            side_effects_cache_write_setting: Some(declared_gates),
            remote_side_effects_cache: Some(RemoteSideEffectsCacheSettings {
                org: "acme".to_string(),
                ..RemoteSideEffectsCacheSettings::default()
            }),
            ..Config::default()
        };
        overrides.apply(&mut config, Path::new("/workspace"));

        assert_eq!(config.side_effects_cache_read(), expected);
        assert_eq!(config.side_effects_cache_write(), expected);
        assert_eq!(
            config.remote_side_effects_cache.map(|remote| remote.org),
            Some("acme".to_string()),
        );
    }
}

#[test]
fn a_repeated_list_setting_accumulates_its_values() {
    let overrides = parsed_overrides(argv([
        "pacquet",
        "install",
        "--hoist-pattern",
        "eslint",
        "--hoist-pattern=babel",
        "--public-hoist-pattern=types",
    ]));

    let mut config = Config::default();
    overrides.apply(&mut config, Path::new("/workspace"));
    assert_eq!(config.hoist_pattern, Some(vec!["eslint".to_string(), "babel".to_string()]));
    assert_eq!(config.public_hoist_pattern, Some(vec!["types".to_string()]));
}

#[test]
fn a_cli_linker_object_keeps_virtual_store_only_patterns_empty() {
    let overrides = parsed_overrides(argv([
        "pacquet",
        "install",
        "--virtual-store-only",
        r#"--config.node-linker={"type":"isolated","hoist":{"public":["eslint"],"private":["*"]}}"#,
    ]));
    let mut config = Config::default();
    overrides.apply(&mut config, Path::new("/workspace"));
    assert_eq!(config.hoist_pattern, Some(vec![]));
    assert_eq!(config.public_hoist_pattern, Some(vec![]));
    config.virtual_store_only = false;
    config.restore_hoist_patterns_after_virtual_store_only();
    assert_eq!(config.hoist_pattern, Some(vec!["*".to_string()]));
    assert_eq!(config.public_hoist_pattern, Some(vec!["eslint".to_string()]));
}

/// `pnpm clean --lockfile` removes lockfiles; it does not turn the
/// `lockfile` setting on.
#[test]
fn a_command_option_wins_over_the_setting_of_the_same_name() {
    let (overrides, remaining) = ConfigOverrides::extract(argv(["pacquet", "clean", "--lockfile"]));
    assert_eq!(remaining, argv(["pacquet", "clean", "--lockfile"]));

    let mut config = Config::default();
    overrides.apply(&mut config, Path::new("/workspace"));
    assert_eq!(config.lockfile, Config::default().lockfile);
}

#[test]
fn settings_apply_on_either_side_of_install_with_a_package() {
    for args in [
        ["pnpm", "install", "valibot", "--offline", "--no-prefer-offline"],
        ["pnpm", "--offline", "--no-prefer-offline", "install", "valibot"],
    ] {
        let overrides = parsed_overrides(argv(args));
        let mut config = Config { prefer_offline: true, ..Config::default() };
        overrides.apply(&mut config, Path::new("/workspace"));
        assert!(config.offline);
        assert!(!config.prefer_offline);
    }
}

mod paths;

mod bare_flags;

mod tls_settings;

/// A setting no table claims is handed to [`Config::current`], keyed by its
/// kebab-case name whichever spelling the command line used.
#[test]
fn unclaimed_dotted_settings_are_kept_for_config_loading() {
    let (overrides, remaining) = ConfigOverrides::extract(argv([
        "pacquet",
        "--config.frozen-lockfile=true",
        "--config.autoInstallPeers=false",
        "--config.network-concurrency=4",
        "install",
    ]));
    assert_eq!(remaining, argv(["pacquet", "install"]));
    assert_eq!(
        overrides.unported_settings(),
        &BTreeMap::from([
            ("auto-install-peers".to_string(), "false".to_string()),
            ("frozen-lockfile".to_string(), "true".to_string()),
            ("network-concurrency".to_string(), "4".to_string()),
        ]),
    );
}

#[test]
fn claimed_dotted_settings_are_not_passed_on() {
    let (overrides, _) = ConfigOverrides::extract(argv([
        "pacquet",
        "--config.node-linker=hoisted",
        "--config.registry=https://example.test",
        "install",
    ]));
    assert!(overrides.unported_settings().is_empty());
}

/// A setting the `--config.` tables claim has to leave the same mark on
/// [`Config::explicit_settings`] as one from a config file, because that
/// record is what `pnpm config get` and `pnpm config list` answer from.
#[test]
fn claimed_dotted_settings_are_recorded_as_explicitly_set() {
    use serde_json::json;

    let cases: [(&str, &str, &str, serde_json::Value); 20] = [
        ("bail", "true", "bail", json!(true)),
        ("ci", "true", "ci", json!(true)),
        ("color", "always", "color", json!("always")),
        ("embed-readme", "true", "embedReadme", json!(true)),
        ("ignore-workspace-root-check", "true", "ignoreWorkspaceRootCheck", json!(true)),
        ("optional", "true", "optional", json!(true)),
        ("pending", "true", "pending", json!(true)),
        ("progress", "true", "progress", json!(true)),
        ("reverse", "true", "reverse", json!(true)),
        ("shell-emulator", "true", "shellEmulator", json!(true)),
        ("skip-manifest-obfuscation", "true", "skipManifestObfuscation", json!(true)),
        ("sort", "true", "sort", json!(true)),
        ("deploy-all-files", "true", "deployAllFiles", json!(true)),
        ("force-legacy-deploy", "true", "forceLegacyDeploy", json!(true)),
        ("inject-workspace-packages", "true", "injectWorkspacePackages", json!(true)),
        ("node-linker", "hoisted", "nodeLinker", json!("hoisted")),
        ("pm-on-fail", "ignore", "pmOnFail", json!("ignore")),
        ("runtime-on-fail", "warn", "runtimeOnFail", json!("warn")),
        // A number, like every other numeric setting pnpm 12 records.
        ("max-sockets", "5", "maxSockets", json!(5)),
        ("package-lock", "false", "packageLock", json!(false)),
    ];

    for (key, value, recorded_as, expected) in cases {
        let (overrides, remaining) = ConfigOverrides::extract([
            OsString::from("pacquet"),
            OsString::from(format!("--config.{key}={value}")),
            OsString::from("install"),
        ]);
        assert_eq!(remaining, argv(["pacquet", "install"]), "{key}");

        let mut config = Config::default();
        overrides.apply(&mut config, Path::new("/workspace"));
        assert_eq!(
            config.explicit_settings.get(recorded_as),
            Some(&expected),
            "--config.{key}={value} was not recorded as {recorded_as} = {expected}",
        );
    }
}
