use super::{
    Args,
    StorageArgs,
    apply_server_overrides,
    apply_storage_overrides,
    cli_matches,
    redacted_report,
    without_env_values,
};
use clap::{
    CommandFactory as _,
    Parser as _,
};
use pnpm_testing_utils::env_guard::EnvGuard;
use pnpr::RegistryError;
use std::{
    ffi::OsStr,
    net::SocketAddr,
    time::Duration,
};

const ENV_VARS: [&str; 13] = [
    "PNPR_CONFIG",
    "PNPR_STORAGE",
    "PNPR_CACHE",
    "PNPR_LISTEN",
    "PNPR_PUBLIC_URL",
    "PNPR_PACKUMENT_TTL",
    "PNPR_OSV",
    "PNPR_OSV_DB",
    "PNPR_UI_DIR",
    "PNPR_DISABLE_REGISTRY",
    "PNPR_DISABLE_RESOLVER",
    "PNPR_DISABLE_ARTIFACTS",
    "PNPR_DISABLE_PIPELINE",
];

/// Hold the env lock with every `PNPR_*` variable cleared, so a parse sees
/// only what the test sets and never what the developer's shell exports.
fn scrubbed_env() -> EnvGuard {
    EnvGuard::scrubbed(ENV_VARS)
}

#[test]
fn every_flag_is_bound_to_the_env_var_named_after_it() {
    let mut bound = Vec::new();
    // A hidden flag is not configuration, so it has no variable.
    for arg in Args::command()
        .get_arguments()
        .filter(|arg| !arg.is_hide_set())
    {
        let long = arg.get_long().expect("every pnpr option has a long flag");
        let expected = format!("PNPR_{}", long.to_uppercase().replace('-', "_"));
        assert_eq!(arg.get_env(), Some(OsStr::new(&expected)), "--{long}");
        bound.push(expected);
    }
    assert_eq!(bound, ENV_VARS);
}

#[test]
fn disable_registry_help() {
    let command = Args::command();
    let registry = command
        .get_arguments()
        .find(|arg| arg.get_long() == Some("disable-registry"))
        .unwrap();
    let help = registry
        .get_long_help()
        .or_else(|| registry.get_help())
        .unwrap()
        .to_string();
    assert!(help.contains("The surface is enabled by default"));
    assert!(!help.contains("registries:"));
}

#[test]
fn disable_artifacts_sets_the_config_override() {
    let _env = scrubbed_env();
    let args = Args::try_parse_from(["pnpr", "--disable-artifacts"]).unwrap();

    let overrides = args.server.features.feature_overrides();

    assert!(overrides.disable_artifacts);
    assert!(!overrides.disable_registry);
    assert!(!overrides.disable_resolver);
    assert!(!overrides.disable_pipeline);
}

#[test]
fn boolean_flags_preserve_following_subcommands() {
    let _env = scrubbed_env();
    let flags = [
        "--disable-registry",
        "--disable-resolver",
        "--disable-artifacts",
        "--disable-pipeline",
        "--osv",
    ];
    let command = Args::command();
    let mut declared_flags: Vec<_> = command
        .get_arguments()
        .filter(|arg| arg.get_num_args() == Some(clap::builder::ValueRange::new(0..=1)))
        .filter(|arg| arg.get_value_parser().type_id() == std::any::TypeId::of::<bool>())
        .map(|arg| format!("--{}", arg.get_long().unwrap()))
        .collect();
    declared_flags.sort_unstable();
    let mut expected_flags = flags;
    expected_flags.sort_unstable();
    assert_eq!(declared_flags, expected_flags);
    for flag in flags {
        let matches = cli_matches(["pnpr", flag, "config", "check"].map(Into::into)).unwrap();
        let args = <Args as clap::FromArgMatches>::from_arg_matches(&matches).unwrap();
        assert!(
            matches!(
                args.command,
                Some(pnpr::Command::Config { action: pnpr::ConfigSubcommand::Check })
            ),
            "{flag}",
        );
        let enabled = match flag {
            "--disable-registry" => args.server.features.disable_registry,
            "--disable-resolver" => args.server.features.disable_resolver,
            "--disable-artifacts" => args.server.features.disable_artifacts,
            "--disable-pipeline" => args.server.features.disable_pipeline,
            "--osv" => args.server.osv_options.osv.unwrap_or(false),
            _ => unreachable!(),
        };
        assert!(enabled, "{flag}");
        let matches = cli_matches(["pnpr", flag, "serve"].map(Into::into)).unwrap();
        let args = <Args as clap::FromArgMatches>::from_arg_matches(&matches).unwrap();
        assert!(matches!(args.command, Some(pnpr::Command::Serve(_))), "{flag}");
    }
    let matches = cli_matches(
        ["pnpr", "-c", "config", "--disable-pipeline", "config", "check"].map(Into::into),
    )
    .unwrap();
    let args = <Args as clap::FromArgMatches>::from_arg_matches(&matches).unwrap();
    assert_eq!(args.config.as_deref(), Some("config".as_ref()));
}

#[test]
fn env_vars_stand_in_for_omitted_flags() {
    let env = scrubbed_env();
    env.set("PNPR_CONFIG", "/etc/pnpr/config.yaml");
    env.set("PNPR_LISTEN", "0.0.0.0:4873");
    env.set("PNPR_STORAGE", "/var/lib/pnpr");
    env.set("PNPR_CACHE", "/var/cache/pnpr");
    env.set("PNPR_PUBLIC_URL", "https://registry.example.com");
    env.set("PNPR_PACKUMENT_TTL", "90s");
    env.set("PNPR_OSV", "1");
    env.set("PNPR_OSV_DB", "/var/cache/osv/all.zip");
    env.set("PNPR_UI_DIR", "/usr/local/share/pnpr/ui");
    env.set("PNPR_DISABLE_REGISTRY", "yes");
    env.set("PNPR_DISABLE_RESOLVER", "true");
    env.set("PNPR_DISABLE_ARTIFACTS", "on");
    env.set("PNPR_DISABLE_PIPELINE", "1");

    let args = Args::try_parse_from(["pnpr"]).unwrap();

    assert_eq!(args.config.as_deref(), Some("/etc/pnpr/config.yaml".as_ref()));
    assert_eq!(args.server.listen, Some("0.0.0.0:4873".parse::<SocketAddr>().unwrap()));
    assert_eq!(args.paths.storage.as_deref(), Some("/var/lib/pnpr".as_ref()));
    assert_eq!(args.paths.cache.as_deref(), Some("/var/cache/pnpr".as_ref()));
    assert_eq!(args.server.public_url.as_deref(), Some("https://registry.example.com"));
    assert_eq!(args.server.packument_ttl, Some(Duration::from_secs(90)));
    assert_eq!(args.server.osv_options.osv, Some(true));
    assert_eq!(args.server.osv_options.osv_db.as_deref(), Some("/var/cache/osv/all.zip".as_ref()));
    assert_eq!(args.server.ui_dir.as_deref(), Some("/usr/local/share/pnpr/ui".as_ref()));
    assert!(args.server.features.disable_registry);
    assert!(args.server.features.disable_resolver);
    assert!(args.server.features.disable_artifacts);
    assert!(args.server.features.disable_pipeline);
}

#[test]
fn omitted_flags_without_env_vars_keep_their_defaults() {
    let _env = scrubbed_env();

    let args = Args::try_parse_from(["pnpr"]).unwrap();

    assert_eq!(args.server.listen, None);
    assert_eq!(args.config, None);
    assert_eq!(args.server.packument_ttl, None);
    assert_eq!(args.server.osv_options.osv, None);
    assert!(!args.server.features.disable_registry);
    assert!(!args.server.features.disable_resolver);
    assert!(!args.server.features.disable_artifacts);
    assert!(!args.server.features.disable_pipeline);
}

#[test]
fn flags_on_the_command_line_win_over_env_vars() {
    let env = scrubbed_env();
    env.set("PNPR_LISTEN", "0.0.0.0:4873");
    env.set("PNPR_PACKUMENT_TTL", "90s");
    env.set("PNPR_DISABLE_ARTIFACTS", "false");

    let args = Args::try_parse_from([
        "pnpr",
        "--listen",
        "127.0.0.1:7677",
        "--packument-ttl",
        "5s",
        "--disable-artifacts",
    ])
    .unwrap();

    assert_eq!(args.server.listen, Some("127.0.0.1:7677".parse::<SocketAddr>().unwrap()));
    assert_eq!(args.server.packument_ttl, Some(Duration::from_secs(5)));
    assert!(args.server.features.disable_artifacts);
}

#[test]
fn falsy_boolean_env_values_leave_the_flag_off() {
    let env = scrubbed_env();
    env.set("PNPR_OSV", "false");
    env.set("PNPR_DISABLE_REGISTRY", "0");
    env.set("PNPR_DISABLE_RESOLVER", "no");
    env.set("PNPR_DISABLE_ARTIFACTS", "off");
    env.set("PNPR_DISABLE_PIPELINE", "false");

    let args = Args::try_parse_from(["pnpr"]).unwrap();

    assert_eq!(args.server.osv_options.osv, Some(false));
    assert!(!args.server.features.disable_registry);
    assert!(!args.server.features.disable_resolver);
    assert!(!args.server.features.disable_artifacts);
    assert!(!args.server.features.disable_pipeline);
}

#[test]
fn invalid_env_values_are_rejected() {
    let env = scrubbed_env();

    env.set("PNPR_OSV", "maybe");
    let err = Args::try_parse_from(["pnpr"]).unwrap_err().to_string();
    assert!(err.contains("'maybe' for '--osv"), "{err}");
    env.set("PNPR_OSV", "true");

    env.set("PNPR_LISTEN", "not-an-address");
    let err = Args::try_parse_from(["pnpr"]).unwrap_err().to_string();
    assert!(err.contains("'not-an-address' for '--listen"), "{err}");
    env.set("PNPR_LISTEN", "127.0.0.1:7677");

    env.set("PNPR_PACKUMENT_TTL", "soon");
    let err = Args::try_parse_from(["pnpr"]).unwrap_err().to_string();
    assert!(err.contains("'soon' for '--packument-ttl"), "{err}");
}

#[test]
fn startup_error_report_redacts_dsn_credentials() {
    let err = RegistryError::Internal {
        reason: "startup failed for postgres://admin:secret@[::1]/pnpr?sslmode=require".to_string(),
    };
    let report = redacted_report(&err).to_string();

    assert!(report.contains("postgres://redacted@[::1]/pnpr?sslmode=require"));
    assert!(!report.contains("admin"));
    assert!(!report.contains("secret"));
}

#[test]
fn gc_parses_registries_and_maintenance_options() {
    let _env = scrubbed_env();
    assert!(Args::try_parse_from(["pnpr", "oci-gc"]).is_err());
    let args = Args::try_parse_from(["pnpr", "gc"]).unwrap();
    assert!(
        matches!(args.command, Some(pnpr::Command::Gc { registry, dry_run: false, min_age }) if registry.is_empty() && min_age == Duration::from_hours(24)),
    );
    let args = Args::try_parse_from([
        "pnpr",
        "-c",
        "registry.yaml",
        "gc",
        "--registry",
        "images",
        "--registry",
        "local",
        "--dry-run",
        "--min-age",
        "0",
    ])
    .unwrap();
    assert!(
        matches!(args.command, Some(pnpr::Command::Gc { registry, dry_run: true, min_age }) if registry == ["images", "local"] && min_age.is_zero()),
    );
    assert!(Args::try_parse_from(["pnpr", "gc", "@scope/pkg@1.0.0"]).is_err());
    assert!(Args::try_parse_from(["pnpr", "verify", "--prune-orphans"]).is_err());
}

#[test]
fn cache_gc_parses_maintenance_options() {
    let _env = scrubbed_env();
    let args = Args::try_parse_from([
        "pnpr",
        "cache-gc",
        "--dry-run",
        "--max-size",
        "10GB",
        "--max-age",
        "3600",
        "--orphans-only",
    ])
    .unwrap();
    assert!(matches!(
        args.command,
        Some(pnpr::Command::CacheGc {
            dry_run: true,
            max_size: Some(ref size),
            max_age: Some(d),
            orphans_only: true,
        }) if size == "10GB" && d.as_secs() == 3600
    ));
}

#[test]
fn pnpr_serve_subcommand_works_as_alias() {
    let _env = scrubbed_env();
    let args = Args::try_parse_from(["pnpr", "serve", "--listen", "0.0.0.0:4873"]).unwrap();
    assert!(
        matches!(args.command, Some(pnpr::Command::Serve(server)) if server.listen == Some("0.0.0.0:4873".parse().unwrap())),
    );
}

#[test]
fn maintenance_subcommands_do_not_accept_server_flags() {
    let _env = scrubbed_env();
    let err =
        Args::try_parse_from(["pnpr", "gc", "--registry", "images", "--listen", "0.0.0.0:4873"])
            .unwrap_err()
            .to_string();
    assert!(err.contains("unexpected argument '--listen'"), "{err}");
}

#[test]
fn interval_valued_flags_accept_units_and_bare_seconds() {
    let _env = scrubbed_env();
    let args = Args::try_parse_from(["pnpr", "--packument-ttl", "5m"]).unwrap();
    assert_eq!(args.server.packument_ttl, Some(Duration::from_mins(5)));

    let args2 = Args::try_parse_from(["pnpr", "--packument-ttl", "300"]).unwrap();
    assert_eq!(args2.server.packument_ttl, Some(Duration::from_mins(5)));

    let gc_args =
        Args::try_parse_from(["pnpr", "gc", "--registry", "img", "--min-age", "2h"]).unwrap();
    assert!(
        matches!(gc_args.command, Some(pnpr::Command::Gc { min_age, .. }) if min_age == Duration::from_hours(2)),
    );
}

/// Load `yaml` as a config file and serve it from `storage` instead.
fn served_from(yaml: &str, storage: &std::path::Path) -> pnpr::Config {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("config.yaml");
    std::fs::write(&path, yaml).unwrap();
    let mut config =
        pnpr::Config::from_yaml(&path, "127.0.0.1:4873".parse().unwrap(), None).unwrap();
    let mut paths = StorageArgs { storage: Some(storage.to_path_buf()), cache: None };
    apply_storage_overrides(&mut config, &mut paths);
    config
}

#[test]
fn a_storage_override_takes_the_default_metadata_database_along() {
    let storage = std::path::Path::new("/srv/pnpr");
    let config = served_from("storage: ./storage\n", storage);
    let metadata = pnpr_config::default_database_path(storage);
    assert_eq!(config.storage.database, pnpr_config::DatabaseBackend::Sqlite(metadata.clone()));
    assert!(matches!(
        config.identity.backend,
        pnpr_config::BackendConfig::Sqlite(ref path) if *path == metadata,
    ));
}

#[test]
fn a_storage_override_takes_the_default_cache_along() {
    let storage = std::path::Path::new("/srv/pnpr");
    let config = served_from("storage: ./storage\n", storage);
    assert_eq!(config.storage.cache_dir, pnpr::default_cache_dir(storage));
}

#[test]
fn a_storage_override_leaves_a_configured_cache_where_it_is() {
    let cache = tempfile::TempDir::new().unwrap();
    let yaml = format!("storage: ./storage\ncache: '{}'\n", cache.path().display());
    let config = served_from(&yaml, std::path::Path::new("/srv/pnpr"));
    assert_eq!(config.storage.cache_dir, cache.path());
}

#[test]
fn a_storage_override_leaves_a_named_metadata_database_where_it_is() {
    let named = tempfile::TempDir::new().unwrap();
    let database = named.path().join("metadata.sqlite");
    let yaml = format!(
        "storage:\n  path: ./storage\n  database:\n    url: 'sqlite:{}'\n",
        database
            .display()
            .to_string()
            .replace('\'', "''"),
    );
    let config = served_from(&yaml, std::path::Path::new("/srv/pnpr"));
    assert_eq!(config.storage.database, pnpr_config::DatabaseBackend::Sqlite(database));
}

/// A database the config names at the default path is the storage
/// directory's own, so it moves the same way.
#[test]
fn a_storage_override_takes_a_database_named_at_the_default_path_along() {
    let storage = std::path::Path::new("/srv/pnpr");
    let config = served_from(
        "storage:\n  path: ./storage\n  database:\n    url: sqlite:./storage/.metadata/metadata.sqlite\n",
        storage,
    );
    assert_eq!(
        config.storage.database,
        pnpr_config::DatabaseBackend::Sqlite(pnpr_config::default_database_path(storage)),
    );
}

#[test]
fn an_env_var_read_by_serve_keeps_the_explicit_top_level_flag() {
    let env = scrubbed_env();
    env.set("PNPR_LISTEN", "127.0.0.1:7677");
    env.set("PNPR_PUBLIC_URL", "https://env.example.com");

    let matches = Args::command()
        .try_get_matches_from(["pnpr", "--listen", "0.0.0.0:4873", "serve"])
        .unwrap();
    let mut args = <Args as clap::FromArgMatches>::from_arg_matches(&matches).unwrap();
    let Some(pnpr::Command::Serve(serve)) = args.command.take() else { panic!("expected serve") };
    let merged = args.server.merge(
        without_env_values(serve, matches.subcommand_matches("serve")),
        matches.subcommand_matches("serve").unwrap(),
    );

    assert_eq!(merged.listen, Some("0.0.0.0:4873".parse::<SocketAddr>().unwrap()));
    assert_eq!(merged.public_url.as_deref(), Some("https://env.example.com"));
}

#[test]
fn explicit_feature_flags_override_environment_with_serve() {
    let env = scrubbed_env();
    for (flag, variable) in [
        ("--disable-registry", "PNPR_DISABLE_REGISTRY"),
        ("--disable-resolver", "PNPR_DISABLE_RESOLVER"),
        ("--disable-artifacts", "PNPR_DISABLE_ARTIFACTS"),
        ("--disable-pipeline", "PNPR_DISABLE_PIPELINE"),
    ] {
        env.set(variable, "true");
        for args in [vec!["pnpr", flag, "false", "serve"], vec!["pnpr", "serve", flag, "false"]] {
            let matches = cli_matches(args.into_iter().map(Into::into)).unwrap();
            let mut parsed = <Args as clap::FromArgMatches>::from_arg_matches(&matches).unwrap();
            let Some(pnpr::Command::Serve(serve)) = parsed.command.take() else {
                panic!("expected serve")
            };
            let merged = parsed.server.merge(
                without_env_values(serve, matches.subcommand_matches("serve")),
                matches.subcommand_matches("serve").unwrap(),
            );
            let disabled = match flag {
                "--disable-registry" => merged.features.disable_registry,
                "--disable-resolver" => merged.features.disable_resolver,
                "--disable-artifacts" => merged.features.disable_artifacts,
                "--disable-pipeline" => merged.features.disable_pipeline,
                _ => unreachable!(),
            };
            assert!(!disabled, "{flag}");
        }
        env.set(variable, "false");
    }
}

#[test]
fn package_export_is_not_a_command() {
    let _env = scrubbed_env();
    let error = Args::try_parse_from(["pnpr", "export", "--out", "backup"]).unwrap_err();
    assert_eq!(error.kind(), clap::error::ErrorKind::InvalidSubcommand);
    assert!(
        !Args::command()
            .get_subcommands()
            .any(|command| command.get_name() == "export"),
    );
    assert!(Args::try_parse_from(["pnpr", "registries", "export"]).is_ok());
}

#[test]
fn a_ui_dir_flag_replaces_the_configured_ui_dir() {
    let _env = scrubbed_env();
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("config.yaml");
    std::fs::write(&path, "ui:\n  dir: ./configured-ui\n").unwrap();
    let mut config =
        pnpr::Config::from_yaml(&path, "127.0.0.1:4873".parse().unwrap(), None).unwrap();
    let args = Args::try_parse_from(["pnpr", "--ui-dir", "/usr/local/share/pnpr/ui"]).unwrap();

    apply_server_overrides(&mut config, &args.server);

    assert_eq!(config.http.ui.dir.as_deref(), Some("/usr/local/share/pnpr/ui".as_ref()));
}
