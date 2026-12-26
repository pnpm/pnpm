use super::{
    super::{
        NetworkConfigInput,
        overlay::build_overlay,
    },
    install_options,
    network_config,
};
use crate::config::resolve_config;
use pnpm_store_dir::STORE_VERSION;

#[test]
fn top_level_fetch_warning_options_override_network_config() {
    let mut options = install_options();
    options.fetch_warn_timeout_ms = Some(1_234);
    options.fetch_min_speed_ki_bps = Some(12);
    options.network_config = Some(NetworkConfigInput {
        fetch_warn_timeout_ms: Some(5_678),
        fetch_min_speed_ki_bps: Some(56),
        ..network_config()
    });

    let overlay = build_overlay(&options, false).expect("overlay");
    assert_eq!(overlay.fetch_warn_timeout_ms, Some(1_234));
    assert_eq!(overlay.fetch_min_speed_ki_bps, Some(12));
}

#[test]
fn resolved_config_applies_trust_lockfile() {
    let dir = tempfile::tempdir().expect("tempdir");

    for (trust_lockfile, expected) in [(Some(false), false), (Some(true), true), (None, false)] {
        let mut options = install_options();
        options.trust_lockfile = trust_lockfile;
        let overlay = build_overlay(&options, false).expect("overlay");
        assert_eq!(resolve_config(dir.path(), &overlay).expect("config").trust_lockfile, expected);
    }
}

#[test]
fn resolved_config_applies_allow_unused_patches() {
    let dir = tempfile::tempdir().expect("tempdir");

    for (allow_unused_patches, expected) in
        [(Some(false), false), (Some(true), true), (None, false)]
    {
        let mut options = install_options();
        options.allow_unused_patches = allow_unused_patches;
        let overlay = build_overlay(&options, false).expect("overlay");
        assert_eq!(
            resolve_config(dir.path(), &overlay).expect("config").allow_unused_patches,
            expected,
        );
    }
}

/// `ignorePackageManifest` carries pnpm's `pnpm fetch` shape into the
/// overlay: post-import linking off, and the modules dir forced back on so
/// an ambient `enableModulesDir: false` cannot leave the virtual store with
/// nowhere to go.
/// Outside a fetch-shaped install the option reaches the config as given;
/// the engine turns it into a run that writes no `node_modules` but fetches
/// every package into the store.
#[test]
fn enable_modules_dir_false_reaches_the_config() {
    let mut options = install_options();
    options.enable_modules_dir = Some(false);

    let overlay = build_overlay(&options, false).expect("overlay");

    assert_eq!(overlay.enable_modules_dir, Some(false));
    assert_eq!(overlay.virtual_store_only, None);
}

#[test]
fn ignore_package_manifest_pins_the_fetch_shaped_config() {
    let mut options = install_options();
    options.ignore_package_manifest = Some(true);
    options.enable_modules_dir = Some(false);

    let overlay = build_overlay(&options, true).expect("overlay");

    assert_eq!(overlay.virtual_store_only, Some(true));
    assert_eq!(overlay.enable_modules_dir, Some(true));
}

/// A `storeDir` a config source set explicitly outranks `pnpmHomeDir`,
/// which only supplies the *default* store location.
#[test]
fn a_configured_store_dir_outranks_pnpm_home_dir() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let home_dir = temp_dir.path().join("pnpm-home");
    let configured_store = temp_dir.path().join("configured-store");
    let project_dir = temp_dir.path().join("project");
    std::fs::create_dir_all(&home_dir).expect("create home dir");
    std::fs::create_dir_all(&project_dir).expect("create project dir");
    std::fs::write(
        project_dir.join("pnpm-workspace.yaml"),
        format!("storeDir: {}\n", configured_store.display()),
    )
    .expect("write workspace yaml");

    let mut options = install_options();
    options.pnpm_home_dir = Some(home_dir.to_string_lossy().into_owned());
    let overlay = build_overlay(&options, false).expect("overlay");
    let config = resolve_config(&project_dir, &overlay).expect("config");

    assert_eq!(config.store_dir.root(), configured_store.join(STORE_VERSION));
}

#[test]
fn resolved_config_applies_add_missing_peer_types() {
    let dir = tempfile::tempdir().expect("tempdir");

    for (add_missing_peer_types, expected) in
        [(Some(true), true), (Some(false), false), (None, true)]
    {
        let mut options = install_options();
        options.add_missing_peer_types = add_missing_peer_types;
        let overlay = build_overlay(&options, false).expect("overlay");
        assert_eq!(
            resolve_config(dir.path(), &overlay).expect("config").add_missing_peer_types,
            expected,
        );
    }
}

#[test]
fn resolved_config_applies_lockfile_format() {
    let dir = tempfile::tempdir().expect("tempdir");

    for (lockfile_format, expected) in [
        (Some("v13"), pnpm_lockfile::LockfileFormat::V13),
        (None, pnpm_lockfile::LockfileFormat::V13),
    ] {
        let mut options = install_options();
        options.lockfile_format = lockfile_format.map(str::to_string);
        let overlay = build_overlay(&options, false).expect("overlay");
        assert_eq!(resolve_config(dir.path(), &overlay).expect("config").lockfile_format, expected);
    }
}

#[test]
fn an_unknown_lockfile_format_is_rejected() {
    for value in ["v9", "v10"] {
        let mut options = install_options();
        options.lockfile_format = Some(value.to_string());
        let Err(error) = build_overlay(&options, false) else {
            panic!("lockfileFormat {value:?} must be rejected");
        };
        assert!(error.reason.contains("invalid lockfileFormat"), "{}", error.reason);
    }
}

#[test]
fn invalid_layout_and_network_values_are_rejected() {
    let mut options = install_options();
    options.node_linker = Some("flat".to_string());
    assert_invalid_option(&options, "nodeLinker");

    let mut options = install_options();
    options.package_import_method = Some("symlink".to_string());
    assert_invalid_option(&options, "packageImportMethod");

    let mut options = install_options();
    options.network_config = Some(NetworkConfigInput {
        local_address: Some("not-an-ip".to_string()),
        ..network_config()
    });
    assert_invalid_option(&options, "networkConfig.localAddress");
}

fn assert_invalid_option(options: &super::super::InstallOptions, option: &str) {
    let Err(error) = build_overlay(options, false) else {
        panic!("an invalid `{option}` must be rejected");
    };
    assert!(error.reason.contains(r#""code":"ERR_PNPM_INVALID_OPTION""#), "{}", error.reason);
    assert!(error.reason.contains(option), "{}", error.reason);
}

#[test]
fn every_declared_layout_value_is_accepted() {
    for node_linker in ["isolated", "hoisted", "pnp", "loaded"] {
        let mut options = install_options();
        options.node_linker = Some(node_linker.to_string());
        assert!(build_overlay(&options, false).is_ok(), "nodeLinker {node_linker:?}");
    }
    let mut options = install_options();
    options.package_import_method = Some("clone-or-copy".to_string());
    assert_eq!(
        build_overlay(&options, false).expect("overlay").package_import_method,
        Some(pnpm_config::PackageImportMethod::CloneOrCopy),
    );
}
