#![expect(
    clippy::default_trait_access,
    reason = "struct-literal test fixtures; field types are evident from the literal and naming each would force ~20 imports"
)]

use super::{
    InstallPackageFromRegistry,
    InstallPackageFromRegistryError,
};
use pipe_trait::Pipe;
use pnpm_config::Config;
use pnpm_lockfile::{
    LockfileResolution,
    TarballResolution,
};
use pnpm_network::{
    RetryOpts,
    ThrottledClient,
};
use pnpm_reporter::{
    LogEvent,
    ProgressMessage,
    Reporter,
    SilentReporter,
};
use pnpm_resolving_npm_resolver::{
    InMemoryPackageMetaCache,
    NpmResolver,
    shared_packument_fetch_locker,
    shared_picked_manifest_cache,
};
use pnpm_resolving_resolver_base::{
    ResolveOptions,
    ResolveResult,
    Resolver,
    WantedDependency,
};
use pnpm_store_dir::{
    SharedVerifiedFilesCache,
    StoreDir,
    StoreIndexFormat,
};
use pnpm_testing_utils_registry::registry::TestRegistry;
use pretty_assertions::assert_eq;
use std::{
    collections::HashMap,
    path::Path,
    sync::{
        Arc,
        Mutex,
        atomic::AtomicU8,
    },
};
use tempfile::tempdir;

fn create_config(
    store_dir: &Path,
    modules_dir: &Path,
    virtual_store_dir: &Path,
    cache_dir: &Path,
) -> Config {
    Config {
        dir: Default::default(),
        unused_patch_policy: Default::default(),
        unused_patch_policies: Default::default(),
        patch_fixes: Default::default(),
        agent_skills_target_root: None,
        node_linker_excluded: Vec::new(),
        prune_direct_dependencies: false,
        tools: std::collections::BTreeMap::new(),
        indexes_by_ecosystem: std::collections::BTreeMap::new(),
        network_concurrency_by_registry: std::collections::BTreeMap::new(),
        publish_branch: None,
        bail: true,
        ci: false,
        source_date_epoch: None,
        progress: true,
        update_notifier: true,
        color: Default::default(),
        embed_readme: false,
        ignore_workspace_root_check: false,
        warn_on_add_to_workspace_root: false,
        ignore_injected_markers: false,
        optional: true,
        package_lock: true,
        pending: false,
        recursive_install: true,
        reverse: false,
        stream: false,
        aggregate_output: false,
        reporter_hide_prefix: None,
        use_stderr: false,
        git_tag_version: true,
        ignore_workspace: false,
        workspace_search_skipped: false,
        workspace_package_patterns: None,
        shell_emulator: false,
        skip_manifest_obfuscation: false,
        sort: true,
        use_beta_cli: false,
        loglevel: Default::default(),
        reporter: Default::default(),
        workspace_key_issues: Default::default(),
        npmrc_warnings: Vec::new(),
        versioning: Default::default(),
        hoist: false,
        hoist_pattern: None,
        public_hoist_pattern: None,
        hoist_patterns_before_virtual_store_only: None,
        extend_node_path: true,
        prefer_symlinked_executables: None,
        shamefully_hoist: false,
        store_dir: StoreDir::new(store_dir),
        skip_store_dir_resolution: false,
        settings_read: Default::default(),
        global_packages_config: None,
        store_dir_placement_skipped: false,
        store_relocation: None,
        state_dir: store_dir.join("state"),
        modules_dir: modules_dir.to_path_buf(),
        macos_backup: Default::default(),
        workspace_includes: None,
        boot_config: None,
        boot_inherited: Default::default(),
        boot_overrides: Default::default(),
        node_linker: Default::default(),
        node_package_map_mode: Default::default(),
        node_package_map_type: Default::default(),
        symlink: false,
        install_state_dir: virtual_store_dir.to_path_buf(),
        configured_virtual_store_dir: None,
        global_virtual_store_before_loaded: None,
        enable_global_virtual_store: false,
        global_shims: Default::default(),
        virtual_store_only: false,
        enable_modules_dir: true,
        global_virtual_store_dir: virtual_store_dir.to_path_buf(),
        global_dir: None,
        global_bin_dir: None,
        global_pkg_dir: None,
        global_bin: None,
        package_import_method: Default::default(),
        modules_cache_max_age: 0,
        virtual_store_dir_max_length: pnpm_config::default_virtual_store_dir_max_length(),
        peers_suffix_max_length: pnpm_config::default_peers_suffix_max_length(),
        lockfile: false,
        lockfile_dir: None,
        configured_lockfile_dir: None,
        prefer_frozen_lockfile: false,
        frozen_lockfile: None,
        optimistic_repeat_install: false,
        skip_runtimes: false,
        engine_strict: false,
        force_ignores_platform: false,
        node_version: None,
        runtime_on_fail: None,
        node_download_mirrors: Default::default(),
        deploy_all_files: false,
        force_legacy_deploy: false,
        shared_workspace_lockfile: true,
        use_git_branch_lockfile: false,
        merge_git_branch_lockfiles: false,
        merge_git_branch_lockfiles_branch_pattern: Vec::new(),
        git_branch_lockfile_name: None,
        git_branch_lockfile_candidates: Vec::new(),
        offline: false,
        prefer_offline: false,
        lockfile_include_tarball_url: false,
        symlinked_lockfile_target_dirs: Vec::new(),
        lockfile_include_resolution_settings: false,
        lockfile_integrity_target: pnpm_lockfile::IntegrityTarget::Resource,
        lockfile_format: pnpm_lockfile::LockfileFormat::default(),
        registry: "https://registry.npmjs.com/".to_string(),
        scope: None,
        registries_by_scope: Default::default(),
        pnpr_server: None,
        cargo: Default::default(),
        python: Default::default(),
        remote_side_effects_cache: None,
        remote_cache: None,
        registries_by_prefix: Default::default(),
        registry_options_by_url: Default::default(),
        auto_install_peers: false,
        auto_install_peers_from_highest_match: false,
        exclude_links_from_lockfile: false,
        hoist_workspace_packages: true,
        hoisting_limits: Default::default(),
        link_workspace_packages: Default::default(),
        save_workspace_protocol: Default::default(),
        inject_workspace_packages: false,
        prefer_workspace_packages: false,
        external_dependencies: Default::default(),
        dedupe_peer_dependents: false,
        project_scoped_optional_peers: false,
        dedupe_peers: false,
        auto_dedupe: false,
        dedupe_direct_deps: true,
        dedupe_injected_deps: false,
        strict_peer_dependencies: false,
        ignore_compatibility_db: false,
        add_missing_peer_types: false,
        resolve_peers_from_workspace_root: false,
        block_exotic_subdeps: false,
        warn_unused_overrides: true,
        unused_permissions_policy: Default::default(),
        verify_store_integrity: true,
        include_workspace_root: false,
        ignore_workspace_cycles: false,
        disallow_workspace_cycles: false,
        strict_store_pkg_content_check: true,
        frozen_store: false,
        store_index_format: StoreIndexFormat::Sqlite,
        force: false,
        isolate_local_directory_imports: false,
        side_effects_cache: true,
        side_effects_cache_readonly: false,
        side_effects_cache_exclude: None,
        side_effects_cache_key: None,
        side_effects_cache_read_setting: None,
        side_effects_cache_write_setting: None,
        fetch_retries: 2,
        fetch_retry_factor: 10,
        fetch_retry_mintimeout: 10_000,
        fetch_retry_maxtimeout: 60_000,
        network_concurrency: pnpm_network::default_network_concurrency(),
        max_sockets: None,
        fetch_timeout: 60_000,
        fetch_warn_timeout_ms: 10_000,
        fetch_min_speed_ki_bps: 50,
        max_tarball_unpacked_size: pnpm_tarball::DEFAULT_MAX_TARBALL_UNPACKED_SIZE,
        user_agent: "pnpm".to_string(),
        npmrc_auth_file: None,
        workspace_dir: None,
        target_workspace_dir: None,
        patched_dependencies: None,
        patched_dependency_hashes_override: None,
        patches_dir: None,
        pnpmfile: None,
        global_pnpmfile: None,
        allow_unused_patches: false,
        config_dependencies: None,
        allow_builds: Default::default(),
        allow_builds_from_permissions: Default::default(),
        allow_builds_override: false,
        allow_skills: Default::default(),
        skills_dirs: Default::default(),
        skills_gitignore: Default::default(),
        agent_skills_disabled: false,
        dangerously_allow_all_builds: false,
        strict_dep_builds: true,
        ignore_scripts: false,
        ignore_pnpmfile: false,
        git_checks: true,
        publish_wait_timeout: 0,
        provenance: None,
        access: None,
        tag_version_prefix: "v".to_string(),
        enable_pre_post_scripts: false,
        script_shell: None,
        node_options: None,
        extra_bin_paths: Default::default(),
        extra_env: Default::default(),
        unsafe_perm: true,
        child_concurrency: 1,
        workspace_concurrency: 1,
        recursive: false,
        filter: Vec::new(),
        filter_prod: Vec::new(),
        filter_order: Vec::new(),
        dependency_filters: Vec::new(),
        workspace_root: false,
        fail_if_no_match: false,
        test_pattern: Vec::new(),
        legacy_dir_filtering: false,
        sync_injected_deps_after_scripts: Vec::new(),
        required_scripts: Vec::new(),
        changed_files_ignore_pattern: Vec::new(),
        git_shallow_hosts: pnpm_config::default_git_shallow_hosts(),
        supported_architectures: None,
        ignored_optional_dependencies: None,
        overrides: None,
        workspace_permission_selectors: Default::default(),
        hook_added_overrides: Default::default(),
        package_extensions: None,
        gh_release_tools: None,
        package_configs: None,
        cache_dir: cache_dir.to_path_buf(),
        dlx_cache_max_age: 24 * 60,
        minimum_release_age: None,
        minimum_release_age_exclude: None,
        minimum_release_age_ignore_missing_time: true,
        minimum_release_age_strict: None,
        reference_time: None,
        trust_lockfile: false,
        trust_policy: Default::default(),
        init_package_manager: true,
        init_type: Default::default(),
        init_author_name: None,
        init_author_email: None,
        init_author_url: None,
        init_license: None,
        init_version: None,
        pm_on_fail: None,
        verify_deps_before_run: Default::default(),
        audit_level: None,
        audit_config: Default::default(),
        audit_cleanup: None,
        trust_policy_exclude: None,
        unused_trust_policy_exclusions: pnpm_workspace::map_settings::UnusedEntryPolicy::Ignore,
        trust_policy_ignore_after: None,
        resolution_mode: Default::default(),
        catalog_mode: Default::default(),
        catalog_prune: false,
        minimum_release_age_exclude_prune: false,
        catalogs: None,
        save_catalog_name: None,
        tag: None,
        save_prefix: None,
        save_exact: false,
        save_peer: false,
        save_types: false,
        registry_supports_time_field: false,
        allowed_deprecated_versions: Default::default(),
        update_config: Default::default(),
        tasks: Default::default(),
        pipelines: Default::default(),
        pipeline_base: Default::default(),
        concurrency_groups: Default::default(),
        peer_dependency_rules: Default::default(),
        auth_headers: Default::default(),
        auth_tokens_by_uri: Default::default(),
        registry_creds_by_uri: Default::default(),
        proxy: Default::default(),
        proxy_keys: Default::default(),
        tls: Default::default(),
        tls_by_uri: Default::default(),
        package_manager_bootstrap: Default::default(),
        explicit_settings: Default::default(),
        cli_settings: Default::default(),
        cli: Default::default(),
        raw_auth_config: Default::default(),
        config_dir: None,
        editor: None,
    }
}

async fn resolve_via_mock(
    registry: &str,
    cache_dir: &Path,
    http_client: Arc<ThrottledClient>,
    alias: &str,
    range: &str,
) -> pnpm_resolving_resolver_base::ResolveResult {
    let mut registries = HashMap::new();
    registries.insert("default".to_string(), registry.to_string());
    let resolver = NpmResolver {
        registries,
        declared_prefixes: pnpm_lockfile::DeclaredRegistryPrefixes::default(),
        metadata: pnpm_resolving_npm_resolver::RegistryMetadataClient {
            http_client,
            auth_headers: Default::default(),
            meta_cache: Arc::new(InMemoryPackageMetaCache::default()),
            fetch_locker: shared_packument_fetch_locker(),
            picked_manifest_cache: shared_picked_manifest_cache(),
            cache_dir: Some(cache_dir.to_path_buf()),
            retry_opts: RetryOpts::default(),
        },
        format: pnpm_resolving_npm_resolver::RegistryMetadataFormat {
            full_metadata: false,
            needs_full_metadata_for: None,
            filter_metadata: false,
            registry_options_by_url: std::sync::Arc::default(),
            minimum_release_age: None,
        },
        cache_policy: pnpm_resolving_npm_resolver::MetadataCachePolicy {
            network: pnpm_config::NetworkPolicy::Online,
            ignore_missing_time_field: true,
        },
        store_view: None,
    };
    let wanted = WantedDependency {
        alias: Some(alias.to_string()),
        bare_specifier: Some(range.to_string()),
        ..WantedDependency::default()
    };
    resolver
        .resolve(&wanted, &ResolveOptions::default())
        .await
        .expect("resolve succeeds against the mock registry")
        .expect("resolver claims the dep")
}

#[tokio::test]
pub async fn should_install_package_from_pre_resolved_result() {
    let mock_instance = TestRegistry::start();
    let store_dir = tempdir().unwrap();
    let modules_dir = tempdir().unwrap();
    let virtual_store_dir = tempdir().unwrap();
    let cache_dir = tempdir().unwrap();

    let mut config = create_config(
        store_dir.path(),
        modules_dir.path(),
        virtual_store_dir.path(),
        cache_dir.path(),
    );
    config.registry = mock_instance.url().to_string();
    let config: &'static Config = config.pipe(Box::new).pipe(Box::leak);

    let http_client = Arc::new(ThrottledClient::new_for_installs());
    let verified_files_cache = SharedVerifiedFilesCache::default();
    let logged_methods = AtomicU8::new(0);

    let resolution = resolve_via_mock(
        &config.registry,
        cache_dir.path(),
        Arc::clone(&http_client),
        "@pnpm.e2e/hello-world-js-bin",
        "1.0.0",
    )
    .await;

    let name_ver = resolution.package.name_ver.as_ref().expect("npm resolver fills name_ver");
    let real_name = name_ver.name.to_string();
    let virtual_store_name = format!("{}@{}", real_name.replace('/', "+"), name_ver.suffix);
    let slot_dir = virtual_store_dir.path().join(&virtual_store_name);

    InstallPackageFromRegistry {
        fetching: crate::RegistryFetchContext {
            http_client: &http_client,
            config,
            store_index: None,
            store_index_writer: None,
            verified_files_cache: &verified_files_cache,
            prefetched_cas_paths: None,
            tarball_mem_cache: &Default::default(),
        },

        logged_methods: &logged_methods,
        requester: "",
        alias: "@pnpm.e2e/hello-world-js-bin",
        resolution: &resolution,
        node_modules_dir: modules_dir.path(),
        slot_dir: &slot_dir,
        first_visit: true,
    }
    .run::<SilentReporter>()
    .await
    .unwrap();

    let virtual_store_path = slot_dir.join("node_modules").join(&real_name);
    assert!(virtual_store_path.is_dir());

    // pacquet writes the symlink contents as a path relative to the
    // link's parent (matching upstream `symlink-dir`), so
    // canonicalize via the link itself rather than comparing
    // `read_link` output against the absolute store path.
    let symlink_path = modules_dir.path().join("@pnpm.e2e/hello-world-js-bin");
    assert_eq!(
        dunce::canonicalize(&symlink_path).expect("canonicalize symlink"),
        dunce::canonicalize(&virtual_store_path).expect("canonicalize virtual store path"),
    );

    drop((store_dir, modules_dir, virtual_store_dir, cache_dir, mock_instance));
}

/// Progress events are per-package signals upstream, not per-edge.
/// Pin the contract here so a future refactor that moves the gate
/// can't quietly reintroduce per-edge spam.
#[tokio::test]
async fn second_visit_skips_progress_emits_but_still_links() {
    static EVENTS: Mutex<Vec<LogEvent>> = Mutex::new(Vec::new());
    EVENTS.lock().unwrap().clear();

    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let mock_instance = TestRegistry::start();
    let store_dir = tempdir().unwrap();
    let modules_dir = tempdir().unwrap();
    let second_parent_dir = tempdir().unwrap();
    let virtual_store_dir = tempdir().unwrap();
    let cache_dir = tempdir().unwrap();

    let mut config = create_config(
        store_dir.path(),
        modules_dir.path(),
        virtual_store_dir.path(),
        cache_dir.path(),
    );
    config.registry = mock_instance.url().to_string();
    let config: &'static Config = config.pipe(Box::new).pipe(Box::leak);

    let http_client = Arc::new(ThrottledClient::new_for_installs());
    let verified_files_cache = SharedVerifiedFilesCache::default();
    let logged_methods = AtomicU8::new(0);

    let resolution = resolve_via_mock(
        &config.registry,
        cache_dir.path(),
        Arc::clone(&http_client),
        "@pnpm.e2e/hello-world-js-bin",
        "1.0.0",
    )
    .await;

    let name_ver = resolution.package.name_ver.as_ref().expect("npm resolver fills name_ver");
    let real_name = name_ver.name.to_string();
    let virtual_store_name = format!("{}@{}", real_name.replace('/', "+"), name_ver.suffix);
    let slot_dir = virtual_store_dir.path().join(&virtual_store_name);

    // First edge: full path. Run, then clear events for the assertion
    // on the second edge.
    InstallPackageFromRegistry {
        fetching: crate::RegistryFetchContext {
            http_client: &http_client,
            config,
            store_index: None,
            store_index_writer: None,
            verified_files_cache: &verified_files_cache,
            prefetched_cas_paths: None,
            tarball_mem_cache: &Default::default(),
        },

        logged_methods: &logged_methods,
        requester: "/proj",
        alias: "first-alias",
        resolution: &resolution,
        node_modules_dir: modules_dir.path(),
        slot_dir: &slot_dir,
        first_visit: true,
    }
    .run::<RecordingReporter>()
    .await
    .expect("first visit installs cleanly");
    EVENTS.lock().unwrap().clear();

    InstallPackageFromRegistry {
        fetching: crate::RegistryFetchContext {
            http_client: &http_client,
            config,
            store_index: None,
            store_index_writer: None,
            verified_files_cache: &verified_files_cache,
            prefetched_cas_paths: None,
            tarball_mem_cache: &Default::default(),
        },

        logged_methods: &logged_methods,
        requester: "/proj",
        alias: "second-alias",
        resolution: &resolution,
        node_modules_dir: second_parent_dir.path(),
        slot_dir: &slot_dir,
        first_visit: false,
    }
    .run::<RecordingReporter>()
    .await
    .expect("second visit symlinks cleanly");

    let kinds: Vec<&'static str> = EVENTS
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| {
            let LogEvent::Progress(log) = event else { return None };
            Some(match &log.message {
                ProgressMessage::Resolved { .. } => "resolved",
                ProgressMessage::Fetched { .. } => "fetched",
                ProgressMessage::FoundInStore { .. } => "found_in_store",
                ProgressMessage::Imported { .. } => "imported",
            })
        })
        .collect();
    assert!(kinds.is_empty(), "second visit must not emit progress events, got {kinds:?}");

    let symlink_path = second_parent_dir.path().join("second-alias");
    assert!(symlink_path.exists() || symlink_path.is_symlink(), "per-parent symlink missing");

    drop((store_dir, modules_dir, second_parent_dir, virtual_store_dir, cache_dir, mock_instance));
}

/// Pin the order with a recording reporter, a regression in either
/// the sequence or the `package_id`/`requester` payload would
/// currently slip through since the tarball-side and
/// frozen-lockfile-side tests don't exercise this code path.
#[tokio::test]
async fn install_emits_progress_sequence() {
    static EVENTS: Mutex<Vec<LogEvent>> = Mutex::new(Vec::new());
    EVENTS.lock().unwrap().clear();

    struct RecordingReporter;
    impl Reporter for RecordingReporter {
        fn emit(event: &LogEvent) {
            EVENTS
                .lock()
                .unwrap()
                .push(event.clone());
        }
    }

    let mock_instance = TestRegistry::start();

    let store_dir = tempdir().unwrap();
    let modules_dir = tempdir().unwrap();
    let virtual_store_dir = tempdir().unwrap();
    let cache_dir = tempdir().unwrap();

    let mut config = create_config(
        store_dir.path(),
        modules_dir.path(),
        virtual_store_dir.path(),
        cache_dir.path(),
    );
    config.registry = mock_instance.url().to_string();
    let config: &'static Config = config.pipe(Box::new).pipe(Box::leak);

    let http_client = Arc::new(ThrottledClient::new_for_installs());
    let verified_files_cache = SharedVerifiedFilesCache::default();
    let logged_methods = AtomicU8::new(0);

    let resolution = resolve_via_mock(
        &config.registry,
        cache_dir.path(),
        Arc::clone(&http_client),
        "@pnpm.e2e/hello-world-js-bin",
        "1.0.0",
    )
    .await;

    let name_ver = resolution.package.name_ver.as_ref().expect("npm resolver fills name_ver");
    let real_name = name_ver.name.to_string();
    let virtual_store_name = format!("{}@{}", real_name.replace('/', "+"), name_ver.suffix);
    let slot_dir = virtual_store_dir.path().join(&virtual_store_name);

    InstallPackageFromRegistry {
        fetching: crate::RegistryFetchContext {
            http_client: &http_client,
            config,
            store_index: None,
            store_index_writer: None,
            verified_files_cache: &verified_files_cache,
            prefetched_cas_paths: None,
            tarball_mem_cache: &Default::default(),
        },

        logged_methods: &logged_methods,
        requester: "/proj",
        alias: "@pnpm.e2e/hello-world-js-bin",
        resolution: &resolution,
        node_modules_dir: modules_dir.path(),
        slot_dir: &slot_dir,
        first_visit: true,
    }
    .run::<RecordingReporter>()
    .await
    .expect("install should succeed against the mock registry");

    let progress: Vec<ProgressMessage> = EVENTS
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            LogEvent::Progress(log) => Some(log.message.clone()),
            _ => None,
        })
        .collect();

    // The mock store is a tempdir, so the first install always goes
    // through the network path → `Fetched` (not `found_in_store`).
    let kinds: Vec<&'static str> = progress
        .iter()
        .map(|message| match message {
            ProgressMessage::Resolved { .. } => "resolved",
            ProgressMessage::Fetched { .. } => "fetched",
            ProgressMessage::FoundInStore { .. } => "found_in_store",
            ProgressMessage::Imported { .. } => "imported",
        })
        .collect();
    assert_eq!(
        kinds,
        vec!["resolved", "fetched", "imported"],
        "unexpected progress sequence: {progress:?}",
    );

    match &progress[0] {
        ProgressMessage::Resolved { package_id, requester } => {
            assert_eq!(package_id, "@pnpm.e2e/hello-world-js-bin@1.0.0");
            assert_eq!(requester, "/proj");
        }
        other => panic!("first event must be Resolved; got {other:?}"),
    }

    drop((store_dir, modules_dir, virtual_store_dir, cache_dir, mock_instance));
}

/// A missing `name_ver` (every non-npm resolver, git / tarball /
/// local) must surface as an error rather than panicking. Pins the
/// install path's contract once the git resolver is wired into the
/// chain.
#[tokio::test]
async fn install_returns_unsupported_resolution_when_name_ver_missing() {
    let store_dir = tempdir().unwrap();
    let modules_dir = tempdir().unwrap();
    let virtual_store_dir = tempdir().unwrap();
    let cache_dir = tempdir().unwrap();

    let config = create_config(
        store_dir.path(),
        modules_dir.path(),
        virtual_store_dir.path(),
        cache_dir.path(),
    );
    let config: &'static Config = config.pipe(Box::new).pipe(Box::leak);

    let http_client = Arc::new(ThrottledClient::new_for_installs());
    let verified_files_cache = SharedVerifiedFilesCache::default();
    let logged_methods = AtomicU8::new(0);

    let resolution = ResolveResult {
        id: "git+ssh://git@example.com/foo/bar.git#deadbeef".into(),
        resolution: LockfileResolution::Tarball(TarballResolution {
            tarball: "https://example.com/foo.tar.gz".to_string(),
            integrity: None,
            revision: None,
            git_hosted: Some(true),
            path: None,
        }),
        resolved_via: "git-repository".to_string(),
        normalized_bare_specifier: Some("github:foo/bar#deadbeef".to_string()),
        alias: Some("bar".to_string()),
        policy_violation: None,
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            name_ver: None,
            latest: None,
            published_at: None,
            manifest: None,
            non_deprecated_alternative: None,
        },
    };

    let slot_dir = virtual_store_dir.path().join("bar@unused");

    let result = InstallPackageFromRegistry {
        fetching: crate::RegistryFetchContext {
            http_client: &http_client,
            config,
            store_index: None,
            store_index_writer: None,
            verified_files_cache: &verified_files_cache,
            prefetched_cas_paths: None,
            tarball_mem_cache: &Default::default(),
        },

        logged_methods: &logged_methods,
        requester: "",
        alias: "bar",
        resolution: &resolution,
        node_modules_dir: modules_dir.path(),
        slot_dir: &slot_dir,
        first_visit: true,
    }
    .run::<SilentReporter>()
    .await;

    match result {
        Err(InstallPackageFromRegistryError::UnsupportedResolution { detail }) => {
            assert!(
                detail.contains("git-repository"),
                "error should name the resolver tag: {detail}",
            );
        }
        other => panic!("expected UnsupportedResolution, got {other:?}"),
    }

    drop((store_dir, modules_dir, virtual_store_dir, cache_dir));
}

/// A tarball/git/file dep whose manifest `name` is a path traversal
/// must be refused before the import writes anything, so a malicious
/// `package.json` can't escape the virtual store's `node_modules` and
/// overwrite files at an attacker-chosen location. The guard fires
/// before the tarball download, so no network access is needed.
#[tokio::test]
async fn install_rejects_traversal_manifest_name() {
    let store_dir = tempdir().unwrap();
    let modules_dir = tempdir().unwrap();
    let virtual_store_dir = tempdir().unwrap();
    let cache_dir = tempdir().unwrap();

    let config = create_config(
        store_dir.path(),
        modules_dir.path(),
        virtual_store_dir.path(),
        cache_dir.path(),
    );
    let config: &'static Config = config.pipe(Box::new).pipe(Box::leak);

    let http_client = Arc::new(ThrottledClient::new_for_installs());
    let verified_files_cache = SharedVerifiedFilesCache::default();
    let logged_methods = AtomicU8::new(0);

    let traversal_name = "@x/../../../../../../OUTSIDE";
    let resolution = ResolveResult {
        id: "https://example.com/foo.tar.gz".into(),
        resolution: LockfileResolution::Tarball(TarballResolution {
            tarball: "https://example.com/foo.tar.gz".to_string(),
            integrity: None,
            revision: None,
            git_hosted: Some(true),
            path: None,
        }),
        resolved_via: "git-repository".to_string(),
        normalized_bare_specifier: None,
        alias: Some("bar".to_string()),
        policy_violation: None,
        package: pnpm_resolving_resolver_base::ResolvedPackageInfo {
            name_ver: None,
            latest: None,
            published_at: None,
            manifest: Some(Arc::new(serde_json::json!({
                "name": traversal_name,
                "version": "1.0.0",
            }))),
            non_deprecated_alternative: None,
        },
    };

    let slot_dir = virtual_store_dir.path().join("bar@1.0.0");

    let result = InstallPackageFromRegistry {
        fetching: crate::RegistryFetchContext {
            http_client: &http_client,
            config,
            store_index: None,
            store_index_writer: None,
            verified_files_cache: &verified_files_cache,
            prefetched_cas_paths: None,
            tarball_mem_cache: &Default::default(),
        },

        logged_methods: &logged_methods,
        requester: "",
        alias: "bar",
        resolution: &resolution,
        node_modules_dir: modules_dir.path(),
        slot_dir: &slot_dir,
        first_visit: true,
    }
    .run::<SilentReporter>()
    .await;

    match result {
        Err(InstallPackageFromRegistryError::InvalidAlias(err)) => {
            assert_eq!(err.alias, traversal_name);
        }
        other => panic!("expected InvalidAlias, got {other:?}"),
    }

    // The traversal must not have materialized anything outside the
    // slot's `node_modules`.
    assert!(
        !virtual_store_dir
            .path()
            .join("OUTSIDE")
            .exists(),
    );
    assert!(
        !slot_dir
            .join("node_modules")
            .join("OUTSIDE")
            .exists(),
    );

    drop((store_dir, modules_dir, virtual_store_dir, cache_dir));
}
