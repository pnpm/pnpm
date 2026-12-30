use super::{
    super::{
        Install,
        ProjectMutation,
    },
    InstallDirs,
};
use crate::{
    AllowBuildPolicy,
    PolicyExcludes,
    VirtualStoreLayout,
};
use pnpm_config::Config;
use pnpm_lockfile::{
    Lockfile,
    MaybeLazyLockfile,
};
use pnpm_modules_yaml::{
    Host,
    read_modules_manifest,
};
use pnpm_package_manifest::{
    DependencyGroup,
    PackageManifest,
};
use pnpm_reporter::{
    LogEvent,
    Reporter,
    SilentReporter,
};
use pnpm_store_dir::STORE_VERSION;
use pnpm_testing_utils_registry::{
    fs::is_symlink_or_junction,
    registry::TestRegistry,
};
use std::sync::Mutex;
use tempfile::tempdir;
use text_block_macros::text_block;

#[tokio::test]
async fn fresh_partial_install_preserves_optional_link_in_warm_gvs_slot() {
    let registry = TestRegistry::start();
    let dir = tempdir().unwrap();
    let store_dir = dir.path().join("pacquet-store");
    let project_root = dir.path().join("project");
    let peer_root = dir.path().join("peer-c");
    let modules_dir = project_root.join("node_modules");
    let virtual_store_dir = modules_dir.join(".pacquet");

    std::fs::create_dir_all(&project_root).expect("create project root");
    std::fs::create_dir_all(&peer_root).expect("create peer root");
    std::fs::write(
        peer_root.join("package.json"),
        serde_json::json!({ "name": "@pnpm.e2e/peer-c", "version": "1.0.0" }).to_string(),
    )
    .expect("write peer manifest");
    let manifest_path = project_root.join("package.json");
    let mut manifest = PackageManifest::create_if_needed(manifest_path).unwrap();
    manifest
        .add_dependency("@pnpm.e2e/abc-optional-peers", "1.0.0", DependencyGroup::Prod)
        .unwrap();
    manifest.add_dependency("@pnpm.e2e/peer-c", "link:../peer-c", DependencyGroup::Prod).unwrap();
    manifest.save().unwrap();

    let mut config = Config::new();
    config.enable_global_virtual_store = true;
    config.store_dir = store_dir.into();
    config.modules_dir = modules_dir;
    config.install_state_dir = virtual_store_dir;
    config.global_virtual_store_dir = config.store_dir.links();
    config.registry = registry.url().to_string();
    let config = config.leak();
    let http_client = std::sync::Arc::new(pnpm_network::ThrottledClient::default());

    Install {
        lockfile_policy: crate::InstallLockfilePolicy {
            frozen: false,
            prefer_frozen: Some(false),
            ignore_manifest_check: false,
            settings: crate::LockfileSettingsPolicy::Check,
            trust: false,
            update_checksums: false,
            excludes: PolicyExcludes::Persist,
            disable_optimistic_repeat: true,
        },
        execution: crate::InstallExecution {
            skip_runtimes: false,
            mutation: ProjectMutation::InstallWorkspace,
            installs_only: true,
            node_linker: pnpm_config::NodeLinker::default(),
            lockfile_only: false,
            dry_run: false,
        },
        resolution: crate::ResolutionInputs {
            update_seed_policy: crate::UpdateSeedPolicy::KeepAll,
            local_filesystem_policy: Default::default(),
            preferred_versions_override: None,
            auth_override: None,
            observer: None,
            peer_issues_sink: None,
            deps_requiring_build_sink: None,
        },
        context: crate::InstallInvocation {
            http_client: &http_client,
            config,
            manifest: &manifest,
            emit_initial_manifest: true,
            lockfile: MaybeLazyLockfile::Loaded(None),
            lockfile_path: None,
        },
        fetching: crate::InstallFetching {
            tarball_mem_cache: Default::default(),
            http_client_arc: std::sync::Arc::clone(&http_client),
            resolved_packages: &Default::default(),
        },
        projects: crate::InstallProjects {
            dependency_groups: [DependencyGroup::Prod, DependencyGroup::Optional],
            supported_architectures: None,
            catalogs_override: None,
            pnpmfile_hook_override: None,
            workspace_projects_override: None,
            dedicated: None,
            discovered_workspace: None,
        },
    }
    .run::<SilentReporter>()
    .await
    .expect("full install should materialize the optional peer link");

    let lockfile = Lockfile::load_wanted_from_dir(&project_root)
        .expect("load wanted lockfile")
        .expect("wanted lockfile exists");
    let snapshot_key = lockfile.snapshots
        .as_ref()
        .expect("snapshots exist")
        .keys()
        .find(|key| key.name.to_string() == "@pnpm.e2e/abc-optional-peers")
        .expect("optional-peers snapshot")
        .clone();
    let allow_build_policy = AllowBuildPolicy::default();
    let layout = VirtualStoreLayout::new(
        config,
        None,
        lockfile.snapshots.as_ref(),
        lockfile.packages.as_ref(),
        Some(&allow_build_policy),
        Some(&project_root),
    );
    let linked_peer = layout
        .slot_dir(&snapshot_key)
        .join("node_modules")
        .join("@pnpm.e2e/peer-c");
    assert!(
        is_symlink_or_junction(&linked_peer).unwrap(),
        "full install must create the optional peer link at {linked_peer:?}",
    );

    Install {
        lockfile_policy: crate::InstallLockfilePolicy {
            frozen: false,
            prefer_frozen: Some(false),
            ignore_manifest_check: false,
            settings: crate::LockfileSettingsPolicy::Check,
            trust: false,
            update_checksums: false,
            excludes: PolicyExcludes::Persist,
            disable_optimistic_repeat: true,
        },
        execution: crate::InstallExecution {
            skip_runtimes: false,
            mutation: ProjectMutation::InstallSome,
            installs_only: true,
            node_linker: pnpm_config::NodeLinker::default(),
            lockfile_only: false,
            dry_run: false,
        },
        resolution: crate::ResolutionInputs {
            update_seed_policy: crate::UpdateSeedPolicy::KeepAll,
            local_filesystem_policy: Default::default(),
            preferred_versions_override: None,
            auth_override: None,
            observer: None,
            peer_issues_sink: None,
            deps_requiring_build_sink: None,
        },
        context: crate::InstallInvocation {
            http_client: &http_client,
            config,
            manifest: &manifest,
            emit_initial_manifest: true,
            lockfile: MaybeLazyLockfile::Loaded(Some(&lockfile)),
            lockfile_path: None,
        },
        fetching: crate::InstallFetching {
            tarball_mem_cache: Default::default(),
            http_client_arc: std::sync::Arc::clone(&http_client),
            resolved_packages: &Default::default(),
        },
        projects: crate::InstallProjects {
            dependency_groups: [DependencyGroup::Prod],
            supported_architectures: None,
            catalogs_override: None,
            pnpmfile_hook_override: None,
            workspace_projects_override: None,
            dedicated: None,
            discovered_workspace: None,
        },
    }
    .run::<SilentReporter>()
    .await
    .expect("partial fresh install should succeed");

    assert!(
        is_symlink_or_junction(&linked_peer).unwrap(),
        "partial install without the optional direct group must preserve {linked_peer:?}",
    );

    drop((dir, registry));
}
/// Under GVS, the `virtualStoreDir` value pacquet persists in
/// `.modules.yaml` must equal the path pnpm writes (i.e.
/// `<storeDir>/v11/links`) not the project-local `node_modules/.pnpm`
/// path pacquet keeps in [`Config::install_state_dir`]. If
/// they diverge, the next `pnpm install` reads the manifest, recomputes
/// `ctx.virtualStoreDir` from the GVS-on path, and trips its
/// `checkCompatibility` with `ERR_PNPM_UNEXPECTED_VIRTUAL_STORE`
/// for every project, forcing the "modules directories will be
/// reinstalled from scratch" prompt on every invocation. The same
/// value is also emitted on the `pnpm:context` channel that
/// `@pnpm/cli.default-reporter` parses, so the same parity rule
/// applies there.
#[tokio::test]
async fn gvs_persists_global_virtual_store_dir_in_modules_yaml_and_context_log() {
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

    let dirs = InstallDirs::new();

    std::fs::create_dir_all(&dirs.project_root).expect("create project root");
    let manifest_path = dirs.project_root.join("package.json");
    let manifest = PackageManifest::create_if_needed(manifest_path).unwrap();

    let mut config = Config::new();
    // GVS on, the whole point of the test.
    config.enable_global_virtual_store = true;
    config.lockfile = false;
    config.store_dir = dirs.store_dir.clone().into();
    config.modules_dir = dirs.modules_dir.clone();
    // The install state stays project-local; the value pnpm sees in
    // `.modules.yaml` / `pnpm:context` is `Config::virtual_store_dir()`,
    // the global virtual store.
    config.install_state_dir = dirs.virtual_store_dir.clone();
    // Source the GVS root from `dirs.store_dir.links()` so the assertion
    // below targets the same v11-suffixed path the
    // [`From<PathBuf> for StoreDir`] impl produces in production. Hard-
    // coding `dirs.store_dir.join("links")` here would drop the `v11`
    // segment and turn the test into a tautology.
    config.global_virtual_store_dir = config.store_dir.links();
    let config = config.leak();

    let lockfile: Lockfile = super::lockfile_with_default_settings(text_block! {
        "lockfileVersion: '9.0'"
        "importers:"
        "  .:"
        "    dependencies: {}"
        "packages: {}"
        "snapshots: {}"
    });

    Install {
        lockfile_policy: crate::InstallLockfilePolicy {
            frozen: true,
            prefer_frozen: None,
            ignore_manifest_check: false,
            settings: crate::LockfileSettingsPolicy::Check,
            trust: false,
            update_checksums: false,
            excludes: PolicyExcludes::Persist,
            disable_optimistic_repeat: false,
        },
        execution: crate::InstallExecution {
            skip_runtimes: false,
            mutation: ProjectMutation::InstallWorkspace,
            installs_only: true,
            node_linker: pnpm_config::NodeLinker::default(),
            lockfile_only: false,
            dry_run: false,
        },
        resolution: crate::ResolutionInputs {
            update_seed_policy: crate::UpdateSeedPolicy::KeepAll,
            local_filesystem_policy: Default::default(),
            preferred_versions_override: None,
            auth_override: None,
            observer: None,
            peer_issues_sink: None,
            deps_requiring_build_sink: None,
        },
        context: crate::InstallInvocation {
            http_client: &Default::default(),
            config,
            manifest: &manifest,
            emit_initial_manifest: true,
            lockfile: MaybeLazyLockfile::Loaded(Some(&lockfile)),
            lockfile_path: None,
        },
        fetching: crate::InstallFetching {
            tarball_mem_cache: Default::default(),
            http_client_arc: std::sync::Arc::new(Default::default()),
            resolved_packages: &Default::default(),
        },
        projects: crate::InstallProjects {
            dependency_groups: [DependencyGroup::Prod],
            supported_architectures: None,
            catalogs_override: None,
            pnpmfile_hook_override: None,
            workspace_projects_override: None,
            dedicated: None,
            discovered_workspace: None,
        },
    }
    .run::<RecordingReporter>()
    .await
    .expect("frozen-lockfile install under GVS should succeed");

    // The path pnpm would have written. `StoreDir::from` appends the
    // [`STORE_VERSION`] suffix to the configured root, so the live
    // value is `<dirs.store_dir>/v11/links` even though the test handed
    // `Config::dirs.store_dir` the un-suffixed root.
    let expected_resolved = dirs.store_dir.join(STORE_VERSION).join("links");

    // Ensure the GVS root exists on disk so `dunce::canonicalize` can
    // resolve it. An empty-lockfile install doesn't link anything into
    // `<dirs.store_dir>/v11/links/`, so the dirs.dir would otherwise be absent.
    std::fs::create_dir_all(&expected_resolved)
        .expect("create GVS links dirs.dir for canonicalize");
    let expected_canonical =
        dunce::canonicalize(&expected_resolved).expect("canonicalize GVS links dirs.dir");

    // `.modules.yaml` is what `pnpm install` reads on the *next*
    // invocation; this is the round-trip pnpm's `checkCompatibility`
    // sees. `read_modules_manifest` normalises the stored relative
    // path back to absolute against `dirs.modules_dir`, so a successful
    // assertion proves both halves: pacquet wrote the GVS path, and
    // the relative form on disk re-resolves to it. Canonicalize the
    // result because `read_modules_manifest`'s
    // `dirs.modules_dir.join(relative)` keeps `..` segments verbatim, while
    // pnpm's `path.relative(modules.virtualStoreDir, opts.virtualStoreDir)`
    // check reduces them before comparing.
    let read_back = read_modules_manifest::<Host>(&dirs.modules_dir)
        .expect("read .modules.yaml")
        .expect("present");
    assert_eq!(
        dunce::canonicalize(&read_back.virtual_store_dir)
            .expect("canonicalize read-back virtualStoreDir"),
        expected_canonical,
        "modules.yaml virtualStoreDir must round-trip to <storeDir>/{STORE_VERSION}/links under GVS",
    );

    // The `pnpm:context` event the default reporter prints in the
    // install header. Same parity rule, different channel, pnpm
    // emits `ctx.virtualStoreDir` (the GVS-mutated value); pacquet
    // must too.
    let captured = EVENTS.lock().unwrap();
    let context_log = captured
        .iter()
        .find_map(|event| match event {
            LogEvent::Context(log) => Some(log),
            _ => None,
        })
        .expect("install emits exactly one pnpm:context event");
    assert_eq!(
        dunce::canonicalize(&context_log.virtual_store_dir)
            .expect("canonicalize context virtualStoreDir"),
        expected_canonical,
        "pnpm:context virtualStoreDir must report the GVS path, matching pnpm's default reporter",
    );

    drop(dirs.dir);
}
