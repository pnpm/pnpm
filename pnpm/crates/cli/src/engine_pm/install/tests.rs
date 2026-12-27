#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]
use super::{
    compute_engine_slot,
    env_lockfile::global_engine_env_root,
    install_then_link,
    link_engine_bins,
    linked_bins,
    package_manager_engine_config,
    resolve_slot,
};
use crate::{
    cli_args::{
        reporter::{
            CliReporter,
            EventFilter,
        },
        self_update::install_pnpm::package_dir,
    },
    engine_pm::channel::{
        EnginePackages,
        PackageManager,
    },
};
use indexmap::IndexMap;
use pnpm_config::{
    CatalogMode,
    Config,
    NodeLinker,
    PackageImportMethod,
    SideEffectsCacheKeySettings,
    TrustPolicy,
};
use pnpm_graph_hasher::{
    host_arch,
    host_libc,
    host_platform,
};
use pnpm_lockfile::{
    EnvLockfile,
    PackageKey,
    PkgName,
    SnapshotDepRef,
    SnapshotEntry,
};
use pnpm_package_is_installable::{
    ArchitectureAxes,
    SupportedArchitectures,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    Reporter,
    SkippedOptionalDependencyLog,
    SkippedOptionalPackage,
    SkippedOptionalReason,
};
use pnpm_store_dir::StoreDir;
use std::{
    collections::HashMap,
    fs,
    path::{
        Path,
        PathBuf,
    },
};

#[test]
fn cache_hit_relinks_missing_pnpm_bin() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let slot = root.path().join("slot");
    let pkg_dir = package_dir(&slot, "pnpm");
    fs::create_dir_all(pkg_dir.join("bin")).expect("create package bin dir");
    fs::write(
        pkg_dir.join("package.json"),
        r#"{"name":"pnpm","version":"6.16.0","bin":{"pnpm":"bin/pnpm.cjs"}}"#,
    )
    .expect("write manifest");
    fs::write(pkg_dir.join("bin").join("pnpm.cjs"), "#!/usr/bin/env node\n")
        .expect("write pnpm bin");
    let bin_dir = slot.join("bin");
    fs::create_dir_all(&bin_dir).expect("create stale bin dir");

    assert!(!linked_bins::are_current(&bin_dir), "nothing has linked these bins yet");

    let linked = link_engine_bins(&slot, "pnpm", false).expect("link bins");

    assert_eq!(linked.bin_dir, bin_dir);
    let pnpm_bin = bin_dir.join("pnpm");
    assert!(pnpm_bin.exists(), "expected pnpm bin at {}", pnpm_bin.display());
    assert!(linked_bins::are_current(&bin_dir), "linking must mark the bins as linked");
}

/// Bins another pnpm linked may be linked differently, so they do not count
/// as linked: the engine install relinks them under the slot lock.
#[test]
fn bins_linked_by_another_pnpm_are_not_current() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let bin_dir = root.path().join("bin");
    fs::create_dir_all(&bin_dir).expect("create bin dir");
    linked_bins::mark_current(&bin_dir).expect("mark the bins as linked");
    assert!(linked_bins::are_current(&bin_dir));

    fs::write(bin_dir.join(".pnpm-engine-linked"), "0.0.0-another").expect("write marker");

    assert!(!linked_bins::are_current(&bin_dir));
}

#[test]
fn cache_hit_relinks_legacy_wrapper_native_binary() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let slot = root.path().join("slot");
    let pkg_dir = package_dir(&slot, "@pnpm/exe");
    fs::create_dir_all(&pkg_dir).expect("create wrapper dir");
    fs::write(
        pkg_dir.join("package.json"),
        r#"{"name":"@pnpm/exe","version":"11.1.2","bin":{"pnpm":"pnpm"}}"#,
    )
    .expect("write manifest");
    write_host_native_binaries(&slot);
    let bin_dir = slot.join("bin");
    fs::create_dir_all(&bin_dir).expect("create stale bin dir");

    let linked = link_engine_bins(&slot, "@pnpm/exe", true).expect("link bins");

    assert_eq!(linked.bin_dir, bin_dir);
    let wrapper_bin = pkg_dir.join(host_executable());
    assert!(wrapper_bin.exists(), "expected native wrapper at {}", wrapper_bin.display());
    let pnpm_bin = bin_dir.join("pnpm");
    assert!(pnpm_bin.exists(), "expected pnpm bin at {}", pnpm_bin.display());
}

#[test]
fn each_version_of_a_package_manager_has_its_own_global_record() {
    let config = Config {
        global_pkg_dir: Some(Path::new("pnpm-home/global/v11").to_path_buf()),
        ..Config::default()
    };
    let env_root = |pm, version| global_engine_env_root(&config, pm, version);
    let envs = Path::new("pnpm-home/package-manager-envs");

    assert_eq!(env_root(PackageManager::Pnpm, "9.3.0").unwrap(), envs.join("pnpm/9.3.0"));
    assert_eq!(env_root(PackageManager::Pnpm, "10.0.0").unwrap(), envs.join("pnpm/10.0.0"));
    assert_eq!(env_root(PackageManager::Npm, "10.0.0").unwrap(), envs.join("npm/10.0.0"));
    assert!(env_root(PackageManager::Pnpm, "../9.3.0").is_err());
}

#[cfg(unix)]
#[test]
fn projects_whose_lockfiles_link_to_one_file_share_the_lock() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let config =
        Config { store_dir: StoreDir::new(root.path().join("store")), ..Config::default() };
    let [target, linked, other] = ["target", "linked", "other"].map(|name| root.path().join(name));
    for dir in [&target, &linked, &other] {
        fs::create_dir(dir).expect("create a project");
    }
    fs::write(target.join("pnpm-lock.yaml"), "").expect("write the lockfile");
    std::os::unix::fs::symlink(target.join("pnpm-lock.yaml"), linked.join("pnpm-lock.yaml"))
        .expect("link the lockfile");
    let lock_path =
        |env_root: &Path| super::locks::package_manager_env_lock_path(&config, env_root);

    assert_eq!(lock_path(&linked), lock_path(&target));
    assert_ne!(lock_path(&other), lock_path(&target));
}

#[test]
fn package_manager_engine_config_uses_global_store() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let project_store_root = root.path().join("repo-controlled-store");
    let global_pkg_dir = root
        .path()
        .join("pnpm-home")
        .join("global")
        .join("v11");
    let config = Config {
        global_pkg_dir: Some(global_pkg_dir),
        store_dir: StoreDir::new(&project_store_root),
        ..Config::default()
    };

    let engine_config = package_manager_engine_config(&config).expect("engine config");

    let expected_store_root = root
        .path()
        .join("pnpm-home")
        .join("package-manager-store")
        .join("v11");
    assert_eq!(engine_config.store_dir.root(), expected_store_root.as_path());
    assert!(
        !engine_config.store_dir.root().starts_with(&project_store_root),
        "engine store must not use project store at {}",
        project_store_root.display(),
    );
}

#[test]
fn package_manager_engine_config_builds_from_scratch_without_project_install_settings() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let global_pkg_dir = root
        .path()
        .join("pnpm-home")
        .join("global")
        .join("v11");
    let cache_dir = root.path().join("cache");
    let target_workspace = root.path().join("workspace");
    let allowed_symlink_dir = root.path().join("allowed-lockfile");

    let mut config = Config {
        global_pkg_dir: Some(global_pkg_dir),
        cache_dir: cache_dir.clone(),
        target_workspace_dir: Some(target_workspace.clone()),
        symlinked_lockfile_target_dirs: vec![allowed_symlink_dir.clone()],
        offline: true,
        prefer_offline: true,
        fetch_retries: 7,
        package_import_method: PackageImportMethod::Copy,
        minimum_release_age: Some(42),
        minimum_release_age_exclude: Some(vec!["pnpm@9.3.0".to_string()]),
        minimum_release_age_exclude_prune: true,
        trust_policy: TrustPolicy::NoDowngrade,
        unused_trust_policy_exclusions: pnpm_workspace::map_settings::UnusedEntryPolicy::Prune,
        node_version: Some("18.0.0".to_string()),
        supported_architectures: Some(SupportedArchitectures::Axes(ArchitectureAxes {
            os: Some(vec!["this-os-does-not-exist".to_string()]),
            cpu: None,
            libc: None,
        })),
        engine_strict: true,
        optional: false,
        ignored_optional_dependencies: Some(vec!["@pnpm/*".to_string()]),
        virtual_store_only: true,
        enable_modules_dir: false,
        symlink: false,
        lockfile_dir: Some(root.path().join("custom-lockfile")),
        configured_lockfile_dir: Some(root.path().join("custom-lockfile")),
        frozen_lockfile: Some(true),
        use_git_branch_lockfile: true,
        git_branch_lockfile_name: Some("pnpm-lock.feature.yaml".to_string()),
        dangerously_allow_all_builds: true,
        side_effects_cache_exclude: Some(vec!["*".to_string()]),
        side_effects_cache_key: Some(SideEffectsCacheKeySettings::default()),
        catalog_mode: CatalogMode::Strict,
        save_catalog_name: Some("default".to_string()),
        pnpr_server: Some("https://pnpr.example.invalid/".to_string()),
        node_linker: NodeLinker::Hoisted,
        overrides: Some(IndexMap::from([("pnpm".to_string(), "1.0.0".to_string())])),
        patched_dependencies: Some(IndexMap::from([("pnpm".to_string(), "p.patch".to_string())])),
        pnpmfile: Some(vec![PathBuf::from("custom.pnpmfile.cjs")]),
        global_pnpmfile: Some(PathBuf::from("global.pnpmfile.cjs")),
        ignore_pnpmfile: false,
        force: true,
        force_ignores_platform: true,
        virtual_store_dir_max_length: 40,
        ..Config::default()
    };
    config.registry = "https://untrusted-project.example/".to_string();
    config.package_manager_bootstrap.registry = "https://trusted-bootstrap.example/".to_string();

    let engine_config = package_manager_engine_config(&config).expect("engine config");

    // Trusted bootstrap, store, network, and supply-chain settings survive.
    assert_eq!(engine_config.registry, "https://trusted-bootstrap.example/");
    assert_eq!(
        engine_config.package_manager_bootstrap.registry,
        "https://trusted-bootstrap.example/",
    );
    assert_eq!(engine_config.cache_dir, cache_dir);
    assert_eq!(engine_config.target_workspace_dir, Some(target_workspace));
    assert_eq!(engine_config.symlinked_lockfile_target_dirs, vec![allowed_symlink_dir]);
    assert!(engine_config.offline);
    assert!(engine_config.prefer_offline);
    assert_eq!(engine_config.fetch_retries, 7);
    assert_eq!(engine_config.package_import_method, PackageImportMethod::Copy);
    assert_eq!(engine_config.minimum_release_age, Some(42));
    assert_eq!(engine_config.minimum_release_age_exclude, Some(vec!["pnpm@9.3.0".to_string()]));
    assert_eq!(engine_config.trust_policy, TrustPolicy::NoDowngrade);

    // Project-scoped settings do not leak into the engine install.
    let defaults = Config::default();
    assert_eq!(engine_config.node_version, None);
    assert_eq!(engine_config.side_effects_cache_key, None);
    assert_eq!(engine_config.supported_architectures, None);
    assert!(!engine_config.engine_strict);
    assert!(engine_config.optional);
    assert_eq!(engine_config.ignored_optional_dependencies, None);
    assert!(!engine_config.virtual_store_only);
    assert!(engine_config.enable_modules_dir);
    assert!(engine_config.symlink);
    assert_eq!(engine_config.lockfile_dir, None);
    assert_eq!(engine_config.configured_lockfile_dir, None);
    assert_eq!(engine_config.frozen_lockfile, None);
    assert!(!engine_config.use_git_branch_lockfile);
    assert_eq!(engine_config.git_branch_lockfile_name, None);
    assert!(!engine_config.dangerously_allow_all_builds);
    assert_eq!(engine_config.side_effects_cache_exclude, None);
    assert_eq!(engine_config.catalog_mode, CatalogMode::Manual);
    assert_eq!(engine_config.save_catalog_name, None);
    assert_eq!(engine_config.pnpr_server, None);
    assert_eq!(engine_config.node_linker, NodeLinker::Isolated);
    assert_eq!(engine_config.overrides, None);
    assert_eq!(engine_config.patched_dependencies, None);
    assert_eq!(engine_config.pnpmfile, None);
    assert_eq!(engine_config.global_pnpmfile, None);
    assert!(engine_config.ignore_pnpmfile);
    assert!(!engine_config.minimum_release_age_exclude_prune);
    assert!(!engine_config.prunes_unused_trust_exclusions());
    assert!(!engine_config.force);
    assert!(!engine_config.force_ignores_platform);
    assert_eq!(engine_config.virtual_store_dir_max_length, defaults.virtual_store_dir_max_length);
}

#[test]
fn package_manager_engine_config_preserves_resolved_minimum_release_age_strict() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let global_pkg_dir = root
        .path()
        .join("pnpm-home")
        .join("global")
        .join("v11");

    let mut implicit_strict_source = Config {
        global_pkg_dir: Some(global_pkg_dir.clone()),
        minimum_release_age: Some(42),
        minimum_release_age_strict: None,
        ..Config::default()
    };
    implicit_strict_source.explicit_settings.insert(
        "minimumReleaseAge".to_string(),
        serde_json::Value::from(42),
    );
    assert!(implicit_strict_source.resolved_minimum_release_age_strict());

    let engine_config =
        package_manager_engine_config(&implicit_strict_source).expect("engine config");
    assert_eq!(engine_config.minimum_release_age_strict, Some(true));
    assert!(engine_config.resolved_minimum_release_age_strict());

    let mut explicit_false_source = implicit_strict_source;
    explicit_false_source.minimum_release_age_strict = Some(false);
    assert!(!explicit_false_source.resolved_minimum_release_age_strict());

    let loose_engine_config =
        package_manager_engine_config(&explicit_false_source).expect("loose engine config");
    assert_eq!(loose_engine_config.minimum_release_age_strict, Some(false));
    assert!(!loose_engine_config.resolved_minimum_release_age_strict());

    let default_source = Config { global_pkg_dir: Some(global_pkg_dir), ..Config::default() };
    let default_engine_config =
        package_manager_engine_config(&default_source).expect("default engine config");
    assert_eq!(default_engine_config.minimum_release_age_strict, Some(false));
    assert!(!default_engine_config.resolved_minimum_release_age_strict());
}

#[test]
fn compute_engine_slot_ignores_project_build_and_cache_settings() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let store_dir = StoreDir::new(root.path().join("package-manager-store"));
    let wrapper_key: PackageKey = "@pnpm/exe@9.3.0".parse().expect("wrapper key");
    let platform_key: PackageKey = "@pnpm/macos-arm64@9.3.0".parse().expect("platform key");
    let mut optional_dependencies = HashMap::new();
    optional_dependencies.insert(
        "@pnpm/macos-arm64".parse::<PkgName>().expect("platform pkg name"),
        "9.3.0".parse::<SnapshotDepRef>().expect("dep ref"),
    );
    let mut env = EnvLockfile::create();
    env.snapshots.insert(
        wrapper_key,
        SnapshotEntry {
            optional_dependencies: Some(optional_dependencies),
            ..SnapshotEntry::default()
        },
    );
    env.snapshots.insert(platform_key, SnapshotEntry::default());
    let engine_packages =
        EnginePackages { wrapper: "@pnpm/exe", pinned: &["@pnpm/exe"], links_native_binary: true };

    let clean_config = Config { store_dir: store_dir.clone(), ..Config::default() };
    let clean_slot = compute_engine_slot(&clean_config, &env, engine_packages, "9.3.0")
        .expect("clean engine slot");

    let dirty_config = Config {
        store_dir,
        dangerously_allow_all_builds: true,
        side_effects_cache_exclude: Some(vec!["*".to_string()]),
        supported_architectures: Some(SupportedArchitectures::Axes(ArchitectureAxes {
            os: Some(vec!["this-os-does-not-exist".to_string()]),
            cpu: None,
            libc: None,
        })),
        ..Config::default()
    };
    let dirty_slot = compute_engine_slot(&dirty_config, &env, engine_packages, "9.3.0")
        .expect("dirty engine slot");

    assert_eq!(dirty_slot, clean_slot);
}

#[cfg(unix)]
#[test]
fn native_engine_replaces_the_placeholder_interpreter_in_existing_shims() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let slot = root.path().join("slot");
    let pkg_dir = package_dir(&slot, "pnpm");
    fs::create_dir_all(&pkg_dir).expect("create wrapper");
    fs::write(
        pkg_dir.join("package.json"),
        r#"{"name":"pnpm","version":"12.99.0","bin":{"pnpm":"pnpm"}}"#,
    )
    .expect("write manifest");
    fs::write(pkg_dir.join("pnpm"), "#!/usr/bin/env node\nthrow Error('placeholder')\n")
        .expect("write placeholder");
    link_engine_bins(&slot, "pnpm", false).expect("link placeholder");
    write_host_native_binaries(&slot);
    for platform in platform_package_dir_names() {
        let binary = package_dir(&slot, &format!("@pnpm/{platform}")).join("pnpm");
        fs::write(&binary, "#!/bin/sh\nprintf 'native engine'\n").expect("write native stand-in");
        let file = fs::File::open(&binary).expect("open native stand-in");
        pnpm_fs::file_mode::make_file_executable(&file).expect("make executable");
    }
    let bins = link_engine_bins(&slot, "pnpm", true).expect("replace native engine");
    let output =
        std::process::Command::new(bins.bin_dir.join("pnpm")).output().expect("run linked engine");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout, b"native engine");
}

#[test]
fn slot_resolution_follows_the_wrapper_symlink_into_the_store() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let install_dir = root.path().join("tmp-install");
    let slot = root
        .path()
        .join("links")
        .join("@pnpm")
        .join("exe")
        .join("9.3.0")
        .join("hash");
    let installed_pkg_dir = package_dir(&slot, "@pnpm/exe");
    fs::create_dir_all(&installed_pkg_dir).expect("create the store package dir");
    let link = package_dir(&install_dir, "@pnpm/exe");
    fs::create_dir_all(link.parent().expect("the wrapper scope dir")).expect("create scope dir");
    pnpm_fs::force_symlink_dir(&installed_pkg_dir, &link).expect("link the wrapper");

    let resolved = resolve_slot(&install_dir, "@pnpm/exe").expect("resolve the slot");

    assert_eq!(resolved, dunce::canonicalize(&slot).expect("canonicalize the slot"));
    assert!(!resolved.to_string_lossy().starts_with(r"\\?\"), "{}", resolved.display());
}

#[test]
fn slot_resolution_rejects_an_engine_materialized_in_the_install_dir() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let install_dir = root.path().join("tmp-install");
    fs::create_dir_all(package_dir(&install_dir, "@pnpm/exe")).expect("create the wrapper dir");

    let error = resolve_slot(&install_dir, "@pnpm/exe").expect_err("an install-dir slot");

    let message = format!("{error}");
    assert!(
        message.contains("did not materialize in the global virtual store"),
        "unexpected error: {message}",
    );
}

fn write_host_native_binaries(slot: &Path) {
    let executable = host_executable();
    for platform_dir_name in platform_package_dir_names() {
        let platform_dir = slot
            .join("node_modules")
            .join("@pnpm")
            .join(platform_dir_name);
        fs::create_dir_all(&platform_dir).expect("create platform dir");
        fs::write(platform_dir.join(executable), b"#!/bin/sh\necho pnpm\n")
            .expect("write native binary");
    }
}

fn host_executable() -> &'static str {
    if host_platform() == "win32" { "pnpm.exe" } else { "pnpm" }
}

fn platform_package_dir_names() -> [String; 2] {
    let platform = host_platform();
    let architecture = normalized_arch(platform, host_arch());
    let libc = host_libc();
    let legacy_platform = match platform {
        "darwin" => "macos",
        "win32" => "win",
        "linux" if libc == "musl" => "linuxstatic",
        "linux" => "linux",
        other => other,
    };
    let libc_suffix = if platform == "linux" && libc == "musl" { "-musl" } else { "" };
    [
        format!("{legacy_platform}-{architecture}"),
        format!("exe.{platform}-{architecture}{libc_suffix}"),
    ]
}

fn normalized_arch<'architecture>(
    platform: &str,
    architecture: &'architecture str,
) -> &'architecture str {
    if platform == "win32" && architecture == "ia32" { "x86" } else { architecture }
}

/// The engine install runs under [`EventFilter::All`], which hides the warning
/// for a platform binary that failed to download.
#[tokio::test]
async fn a_missing_native_binary_names_the_download_that_failed() {
    let root = tempfile::TempDir::new().expect("tmp dir");
    let slot = root.path().join("slot");
    let wrapper_dir = package_dir(&slot, "@pnpm/exe");
    fs::create_dir_all(&wrapper_dir).expect("create wrapper dir");
    fs::write(wrapper_dir.join("package.json"), r#"{"name":"@pnpm/exe","version":"9.3.0"}"#)
        .expect("write manifest");
    let install = async {
        let _quiet = EventFilter::All.apply();
        CliReporter::emit(&LogEvent::SkippedOptionalDependency(SkippedOptionalDependencyLog {
            level: LogLevel::Debug,
            details: Some("Failed to fetch https://user:secret@registry.test/linux-x64.tgz".into()),
            package: SkippedOptionalPackage::Installed {
                id: "@pnpm/linux-x64@9.3.0".to_string(),
                name: "@pnpm/linux-x64".to_string(),
                version: "9.3.0".to_string(),
            },
            parents: None,
            prefix: slot.display().to_string(),
            reason: SkippedOptionalReason::FetchFailure,
        }));
        Ok(())
    };

    let Err(error) =
        install_then_link(install, |()| link_engine_bins(&slot, "@pnpm/exe", true)).await
    else {
        panic!("linking an engine without its native binary must fail");
    };

    let causes: Vec<String> = error
        .chain()
        .map(ToString::to_string)
        .collect();
    dbg!(&causes);
    assert_eq!(
        causes[0],
        "@pnpm/linux-x64@9.3.0 could not be downloaded: Failed to fetch https://registry.test/linux-x64.tgz",
    );
    assert!(causes[1].contains("native binary was found"));
}
