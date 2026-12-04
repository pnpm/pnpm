use super::{
    super::CreateVirtualStore,
    DUMMY_SHA512,
    SeededStoreInstall,
    directory_metadata,
    git_hosted_tarball_metadata,
    git_metadata,
    gvs_layout,
    key,
    metadata_with_integrity,
    name,
    slot_link,
    snapshot_with_dep,
    tarball_metadata_without_integrity,
};
use crate::{
    CheckVerdict,
    ConcurrentCheck,
    create_virtual_store::cache_keys::snapshot_cache_key,
    install_package_by_snapshot::host_platform_selector,
};
use pnpm_lockfile::{
    LockfileEntries,
    PackageKey,
    PkgName,
    SnapshotEntry,
};
use pnpm_reporter::SilentReporter;
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    fs,
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            AtomicU8,
            Ordering,
        },
    },
};

/// A cold batch served from the tarball mem cache: `cold-00` carries a
/// postinstall script, the others are build-free.
struct ColdMemCacheBatch {
    _root: tempfile::TempDir,
    workspace_root: std::path::PathBuf,
    config: &'static pnpm_config::Config,
    snapshots: HashMap<PackageKey, SnapshotEntry>,
    packages: HashMap<PackageKey, pnpm_lockfile::PackageMetadata>,
    mem_cache: Arc<pnpm_tarball::MemCache>,
}

impl ColdMemCacheBatch {
    fn new(package_count: usize) -> Self {
        use pnpm_config::{
            Config,
            PackageImportMethod,
        };
        use pnpm_tarball::{
            CacheValue,
            CachedTarball,
            MemCache,
            package_mem_cache_key,
        };

        let root = tempfile::tempdir().expect("create temp dir");
        let workspace_root = root.path().join("workspace");
        fs::create_dir_all(&workspace_root).expect("create workspace root");
        let modules_dir = workspace_root.join("node_modules");
        let virtual_store_dir = modules_dir.join(".pacquet");
        let store_dir = root.path().join("store");

        let mut config = Config::new();
        config.registry = "https://registry.test".to_string();
        config.store_dir = store_dir.into();
        config.global_virtual_store_dir = config.store_dir.links();
        config.modules_dir = modules_dir;
        config.install_state_dir = virtual_store_dir;
        config.package_import_method = PackageImportMethod::Copy;
        config.offline = true;

        let mut snapshots = HashMap::new();
        let mut packages = HashMap::new();
        let mem_cache = Arc::new(MemCache::default());
        for index in 0..package_count {
            let package_name = format!("cold-{index:02}");
            let package_key = key(&package_name, "1.0.0");
            let source_dir = workspace_root.join("prefetched").join(&package_name);
            fs::create_dir_all(&source_dir).expect("create prefetched package dir");
            let manifest_path = source_dir.join("package.json");
            let manifest = if index == 0 {
                format!(
                    r#"{{"name":"{package_name}","version":"1.0.0","scripts":{{"postinstall":"node build.js"}}}}"#,
                )
            } else {
                format!(r#"{{"name":"{package_name}","version":"1.0.0"}}"#)
            };
            let parsed_manifest: serde_json::Value =
                serde_json::from_str(&manifest).expect("parse package manifest");
            fs::write(&manifest_path, manifest).expect("write package manifest");
            let index_path = source_dir.join("index.js");
            fs::write(&index_path, "module.exports = true\n").expect("write package body");

            let cas_paths = HashMap::from([
                ("package.json".to_string(), manifest_path.into()),
                ("index.js".to_string(), index_path.into()),
            ]);
            let bins = Some(Arc::new(std::collections::BTreeMap::from([(
                package_name.clone(),
                pnpm_package_manifest::PackageBin {
                    path: "index.js".to_string(),
                    prog: Some("node".to_string()),
                    args: String::new(),
                },
            )])));
            mem_cache.insert(
                package_mem_cache_key(
                    &format!("https://registry.test/{package_name}/-/{package_name}-1.0.0.tgz"),
                    Some(&DUMMY_SHA512.parse().expect("parse integrity")),
                    false,
                ),
                Arc::new(tokio::sync::RwLock::new(CacheValue::Available(Arc::new(
                    CachedTarball {
                        files: Arc::new(cas_paths),
                        manifest: Some(parsed_manifest),
                        requires_build: None,
                        bins,
                    },
                )))),
            );

            snapshots.insert(package_key.clone(), SnapshotEntry::default());
            packages.insert(package_key.without_peer(), metadata_with_integrity(DUMMY_SHA512));
        }

        ColdMemCacheBatch {
            _root: root,
            workspace_root,
            config: config.leak(),
            snapshots,
            packages,
            mem_cache,
        }
    }

    async fn run(
        &self,
        probe: &crate::create_virtual_dir_by_snapshot::tests::LinkConcurrencyProbe,
        check: Option<ConcurrentCheck<'_>>,
    ) -> Result<super::super::CreateVirtualStoreOutput, super::super::CreateVirtualStoreError> {
        use crate::{
            AllowBuildPolicy,
            SkippedSnapshots,
            VirtualStoreLayout,
        };
        use pnpm_config::NodeLinker;
        use pnpm_store_dir::StoreIndexWriter;
        use pnpm_tarball::SharedReportedProgressKeys;

        let allow_build_policy = AllowBuildPolicy::default();
        let layout = VirtualStoreLayout::new(
            self.config,
            None,
            Some(&self.snapshots),
            Some(&self.packages),
            Some(&allow_build_policy),
            None,
        );
        let skipped = SkippedSnapshots::new();
        let logged_methods = AtomicU8::new(0);
        let progress_reported = SharedReportedProgressKeys::default();
        let (store_index_writer, writer_task) = StoreIndexWriter::spawn(&self.config.store_dir);
        let requester = self.workspace_root.to_string_lossy().into_owned();

        let output = CreateVirtualStore {
            fetching: crate::VirtualStoreFetchInputs {
                http_client: &pnpm_network::ThrottledClient::default(),
                store_index_writer: &store_index_writer,
                store_context: None,
                cas_prefetch: None,
                progress_reported: &progress_reported,
                tarball_mem_cache: Some(&self.mem_cache),
                custom_fetcher_session: None,
                planned_canonical_fetches: None,
            },
            selection: crate::SnapshotSelection {
                skipped: &skipped,
                include_optional: true,
                supported_architectures: None,
                known_requires_build: None,
                known_bins: None,
                rebuild: None,
            },
            ctx: &crate::InstallContext {
                caches: crate::InstallCaches {
                    logged_methods: &logged_methods,
                    swap_lock: None,
                    git_source_cache: &pnpm_git_fetcher::GitSourceCache::default(),
                    materialized_graph: std::sync::Arc::default(),
                    dir_clone_cache: None,
                },

                linker: crate::ModuleLinkerContext {
                    layout: &layout,
                    kind: NodeLinker::Isolated,
                    bin_options: &pnpm_cmd_shim::LinkBinsOptions::default(),
                },
                config: self.config,
                workspace_root: &self.workspace_root,
                requester: &requester,

                allow_build_policy: &allow_build_policy,
            },

            entries: LockfileEntries {
                packages: Some(&self.packages),
                snapshots: Some(&self.snapshots),
            },
            current_entries: LockfileEntries::default(),
            importers: &HashMap::new(),

            dir_clone_cache: None,

            link_concurrency_probe: Some(probe),
        }
        .run_with_check::<SilentReporter>(check)
        .await;

        drop(store_index_writer);
        writer_task.await.expect("join store-index writer").expect("flush store-index writer");
        output
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cold_batch_links_slots_in_parallel() {
    if rayon::current_num_threads() < 2 {
        eprintln!(
            "skipping cold-batch concurrency assertion with rayon_threads={}",
            rayon::current_num_threads(),
        );
        return;
    }

    let batch = ColdMemCacheBatch::new(4);
    // Hold the first pass until every capture is in, so it has slots to
    // link side by side.
    let probe =
        crate::create_virtual_dir_by_snapshot::tests::LinkConcurrencyProbe::gating_first_cold_pass(
            4,
        )
        .and_waiting_for_overlap();
    let output = batch
        .run(&probe, None)
        .await
        .expect("all-cold virtual-store creation should succeed from the mem cache");

    assert!(
        probe.max_concurrent() >= 2,
        "cold-batch slot linking must overlap; observed max_concurrent={} with rayon_threads={}",
        probe.max_concurrent(),
        rayon::current_num_threads(),
    );
    let cold_a = key("cold-00", "1.0.0");
    let cold_b = key("cold-01", "1.0.0");
    assert_eq!(output.requires_build_by_snapshot.get(&cold_a), Some(&true));
    assert_eq!(output.requires_build_by_snapshot.get(&cold_b), Some(&false));
    assert!(
        output.package_manifests.contains_key(&cold_a),
        "cold-batch packages must populate package_manifests",
    );
    assert!(
        output.package_manifests.contains_key(&cold_b),
        "cold-batch packages must populate package_manifests",
    );
    assert!(
        !output.package_bins.contains_key(&cold_a),
        "packages with requiresBuild: true must not populate precalculated package_bins",
    );
    assert!(
        output.package_bins.contains_key(&cold_b),
        "build-free cold-batch packages must populate precalculated package_bins",
    );
    assert_eq!(
        output.snapshot_placement.materialized.into_iter().collect::<HashSet<_>>(),
        HashSet::from([cold_a, cold_b, key("cold-02", "1.0.0"), key("cold-03", "1.0.0"),]),
    );
}
/// A link pass must not stall the downloads: the probe holds the first
/// pass until every capture is delivered, which only a drain that keeps
/// running during the pass can reach. The batch is larger than any chunk
/// a drain might link in-task between completions.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cold_downloads_complete_while_a_link_pass_runs() {
    const PACKAGE_COUNT: usize = 40;

    let batch = ColdMemCacheBatch::new(PACKAGE_COUNT);
    let probe =
        crate::create_virtual_dir_by_snapshot::tests::LinkConcurrencyProbe::gating_first_cold_pass(
            PACKAGE_COUNT,
        );
    let output = batch
        .run(&probe, None)
        .await
        .expect("all-cold virtual-store creation should succeed from the mem cache");

    assert_eq!(
        probe.first_cold_pass_delivered(),
        Some(PACKAGE_COUNT),
        "the first link pass started before the drain delivered every capture",
    );
    assert_eq!(output.snapshot_placement.materialized.len(), PACKAGE_COUNT);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_aborting_concurrent_check_stops_the_fetch() {
    let batch = ColdMemCacheBatch::new(4);
    let probe = crate::create_virtual_dir_by_snapshot::tests::LinkConcurrencyProbe::default();
    let check: ConcurrentCheck<'_> = Box::pin(async { CheckVerdict::Abort });

    let outcome = batch.run(&probe, Some(check)).await;

    assert!(
        matches!(outcome, Err(super::super::CreateVirtualStoreError::ConcurrentCheckAborted)),
        "an aborting check fails the fetch: {:?}",
        outcome
            .as_ref()
            .err()
            .map(ToString::to_string),
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verification_can_make_a_locked_tarball_available_during_the_cold_batch() {
    let mut batch = ColdMemCacheBatch::new(3);
    let url = "https://registry.test/cold-01@1.0.0";
    let integrity: ssri::Integrity = DUMMY_SHA512.parse().unwrap();
    for (name, tarball) in
        [("cold-00", "https://registry.test/cold-00/-/cold-00-1.0.0.tgz"), ("cold-01", url)]
    {
        let metadata = batch.packages
            .get_mut(&key(name, "1.0.0"))
            .unwrap();
        metadata.resolution =
            pnpm_lockfile::LockfileResolution::Tarball(pnpm_lockfile::TarballResolution {
                tarball: tarball.to_string(),
                integrity: Some(integrity.clone()),
                revision: None,
                git_hosted: None,
                path: None,
            });
    }
    let canonical = pnpm_tarball::package_mem_cache_key(
        "https://registry.test/cold-01/-/cold-01-1.0.0.tgz",
        Some(&integrity),
        false,
    );
    let explicit = pnpm_tarball::package_mem_cache_key(url, Some(&integrity), false);
    let (_, archive) = batch.mem_cache.remove(&canonical).unwrap();
    let package = key("cold-02", "1.0.0");
    let mut digest = ssri::IntegrityOpts::new().algorithm(ssri::Algorithm::Sha512);
    digest.input(b"revision tarball");
    let integrity = digest.result();
    let revision = pnpm_lockfile::TarballRevision::try_from(1).unwrap();
    batch.packages.get_mut(&package).unwrap().resolution =
        pnpm_lockfile::LockfileResolution::Registry(pnpm_lockfile::RegistryResolution {
            integrity: integrity.clone(),
            revision: Some(revision),
        });
    let original = pnpm_tarball::package_mem_cache_key(
        "https://registry.test/cold-02/-/cold-02-1.0.0.tgz",
        Some(&DUMMY_SHA512.parse().unwrap()),
        false,
    );
    let revised = pnpm_tarball::package_mem_cache_key(
        "https://registry.test/cold-02@1.0.0+r1",
        Some(&integrity),
        true,
    );
    let (_, revision_archive) = batch.mem_cache.remove(&original).unwrap();
    let probe = crate::create_virtual_dir_by_snapshot::tests::LinkConcurrencyProbe::default();
    let check: ConcurrentCheck<'_> = Box::pin(async {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while probe.total_entered() == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the canonical tarball can be linked during verification");
        batch.mem_cache.insert(explicit, archive);
        batch.mem_cache.insert(revised, revision_archive);
        CheckVerdict::Continue
    });
    let output = batch
        .run(&probe, Some(check))
        .await
        .unwrap();
    assert_eq!(output.snapshot_placement.materialized.len(), 3);
}

/// The check only reaches its verdict once every slot is linked, so the
/// fetch has to keep driving it after its own work is done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fetch_drives_its_concurrent_check_to_the_verdict() {
    let batch = ColdMemCacheBatch::new(4);
    let probe = crate::create_virtual_dir_by_snapshot::tests::LinkConcurrencyProbe::default();
    let settled = AtomicBool::new(false);
    let check: ConcurrentCheck<'_> = Box::pin(async {
        while probe.total_entered() < 4 {
            tokio::task::yield_now().await;
        }
        settled.store(true, Ordering::SeqCst);
        CheckVerdict::Continue
    });

    let output = batch
        .run(&probe, Some(check))
        .await
        .expect("a continuing check leaves the fetch's outcome alone");

    assert!(
        settled.load(Ordering::SeqCst),
        "the check must reach its verdict before the fetch returns",
    );
    assert_eq!(output.snapshot_placement.materialized.len(), 4);
}
/// `select!` polls its branches in random order, so the race repeats
/// until an unbiased order would have let the finished work win.
#[tokio::test]
async fn a_ready_check_is_polled_before_ready_work() {
    for _ in 0..64 {
        let mut check: Option<ConcurrentCheck<'_>> = Some(Box::pin(async { CheckVerdict::Abort }));

        let outcome = super::super::run_checked(&mut check, async { Ok(()) }).await;

        assert!(
            matches!(outcome, Err(super::super::CreateVirtualStoreError::ConcurrentCheckAborted)),
            "the ready check must decide before the ready work returns: {outcome:?}",
        );
        assert!(check.is_none(), "the check settles once it reaches its verdict");
    }
}
/// A warm global-virtual-store slot is skipped without its store row's
/// CAS blobs being checked: nothing imports them, and the row still
/// feeds the build phase.
#[tokio::test]
async fn skipped_warm_slot_keeps_its_store_row_without_checking_cas_blobs() {
    let install = SeededStoreInstall::new(None);
    let first = install.run().await.expect("seeded store satisfies the offline install");
    assert_eq!(
        first.snapshot_placement.materialized.as_slice(),
        std::slice::from_ref(&install.package_key),
    );

    fs::remove_file(&install.body_blob).expect("remove the CAS blob behind index.js");

    let second = install.run().await.expect("an existing slot needs no CAS blob");
    assert!(
        second.snapshot_placement.materialized.is_empty(),
        "the slot is current: {:?}",
        second.snapshot_placement.materialized,
    );
    assert_eq!(second.requires_build_by_snapshot.get(&install.package_key), Some(&false));
}
/// A skipped slot's row is still checked when it carries a side-effects
/// overlay: the build phase's cache hit imports the overlay's base files
/// into the slot, so a row whose CAS blob is gone must not reach it.
#[tokio::test]
async fn skipped_warm_slot_with_a_side_effects_row_is_still_checked() {
    let install = SeededStoreInstall::new(Some(b"module.exports = 'built'\n"));
    let first = install.run().await.expect("seeded store satisfies the offline install");
    assert_eq!(first.requires_build_by_snapshot.get(&install.package_key), Some(&false));
    assert!(
        first.side_effects.maps.contains_key(&install.package_key),
        "the seeded side-effects row must reach the build phase while its files verify",
    );

    fs::remove_file(&install.body_blob).expect("remove the CAS blob behind index.js");

    let second = install.run().await.expect("an existing slot needs no CAS blob");
    assert!(
        second.snapshot_placement.materialized.is_empty(),
        "the slot is current: {:?}",
        second.snapshot_placement.materialized,
    );
    assert!(
        !second.side_effects.maps.contains_key(&install.package_key),
        "a row that failed its files check must not feed the build phase",
    );
    assert_eq!(
        second.requires_build_by_snapshot.get(&install.package_key),
        None,
        "a row that failed its files check must be dropped entirely",
    );
}
/// Under the global virtual store, peer variants hashing to one slot
/// directory must produce one link task through the whole
/// [`CreateVirtualStore::run`] pass, the probe's lifetime counter
/// distinguishes a real dedup from duplicates that happened to
/// serialize.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gvs_link_pass_materializes_shared_slot_once() {
    use crate::{
        AllowBuildPolicy,
        SkippedSnapshots,
        VirtualStoreLayout,
    };
    use pnpm_config::{
        Config,
        NodeLinker,
        PackageImportMethod,
    };
    use pnpm_store_dir::StoreIndexWriter;
    use pnpm_tarball::{
        CacheValue,
        CachedTarball,
        MemCache,
        SharedReportedProgressKeys,
        package_mem_cache_key,
    };

    let root = tempfile::tempdir().expect("create temp dir");
    let workspace_root = root.path().join("workspace");
    fs::create_dir_all(&workspace_root).expect("create workspace root");
    let modules_dir = workspace_root.join("node_modules");
    let store_dir = root.path().join("store");

    let mut config = Config::new();
    config.registry = "https://registry.test".to_string();
    config.store_dir = store_dir.into();
    config.modules_dir = modules_dir.clone();
    config.install_state_dir = modules_dir.join(".pacquet");
    config.enable_global_virtual_store = true;
    config.global_virtual_store_dir = root.path().join("links");
    config.package_import_method = PackageImportMethod::Copy;
    config.offline = true;
    let config = config.leak();

    let mut snapshots = HashMap::new();
    let mut packages = HashMap::new();
    let mem_cache = Arc::new(MemCache::default());
    for package_name in ["shared", "solo"] {
        let source_dir = workspace_root.join("prefetched").join(package_name);
        fs::create_dir_all(&source_dir).expect("create prefetched package dir");
        let manifest_path = source_dir.join("package.json");
        fs::write(&manifest_path, format!(r#"{{"name":"{package_name}","version":"1.0.0"}}"#))
            .expect("write package manifest");
        let cas_paths = HashMap::from([("package.json".to_string(), manifest_path.into())]);
        mem_cache.insert(
            package_mem_cache_key(
                &format!("https://registry.test/{package_name}/-/{package_name}-1.0.0.tgz"),
                Some(&DUMMY_SHA512.parse().expect("parse integrity")),
                false,
            ),
            Arc::new(tokio::sync::RwLock::new(CacheValue::Available(CachedTarball::from_files(
                cas_paths,
            )))),
        );
        packages.insert(
            key(package_name, "1.0.0").without_peer(),
            metadata_with_integrity(DUMMY_SHA512),
        );
    }
    // Two variants of `shared`, one bare and one peer-suffixed, with
    // identical dependency sets, the collision the fix is about.
    snapshots.insert(key("shared", "1.0.0"), SnapshotEntry::default());
    snapshots.insert(key("shared", "1.0.0(peer@1.0.0)"), SnapshotEntry::default());
    snapshots.insert(key("solo", "1.0.0"), SnapshotEntry::default());

    let allow_build_policy = AllowBuildPolicy::default();
    let layout = VirtualStoreLayout::new(
        config,
        Some("linux-x64-node22"),
        Some(&snapshots),
        Some(&packages),
        Some(&allow_build_policy),
        None,
    );
    assert_eq!(
        layout.slot_dir(&key("shared", "1.0.0")),
        layout.slot_dir(&key("shared", "1.0.0(peer@1.0.0)")),
        "precondition: the variants must share one slot",
    );
    assert_ne!(
        layout.slot_dir(&key("shared", "1.0.0")),
        layout.slot_dir(&key("solo", "1.0.0")),
        "precondition: distinct packages must not share a slot",
    );

    let skipped = SkippedSnapshots::new();
    let logged_methods = AtomicU8::new(0);
    let progress_reported = SharedReportedProgressKeys::default();
    let (store_index_writer, writer_task) = StoreIndexWriter::spawn(&config.store_dir);
    let requester = workspace_root.to_string_lossy().into_owned();
    // One pass over all three captures, so the dedup is observable:
    // variants that land in different passes each run a link task, and
    // the later one short-circuits on the slot's completion marker.
    let probe =
        crate::create_virtual_dir_by_snapshot::tests::LinkConcurrencyProbe::gating_first_cold_pass(
            3,
        );

    CreateVirtualStore {
        fetching: crate::VirtualStoreFetchInputs {
            http_client: &pnpm_network::ThrottledClient::default(),
            store_index_writer: &store_index_writer,
            store_context: None,
            cas_prefetch: None,
            progress_reported: &progress_reported,
            tarball_mem_cache: Some(&mem_cache),
            custom_fetcher_session: None,
            planned_canonical_fetches: None,
        },
        selection: crate::SnapshotSelection {
            skipped: &skipped,
            include_optional: true,
            supported_architectures: None,
            known_requires_build: None,
            known_bins: None,
            rebuild: None,
        },
        ctx: &crate::InstallContext {
            caches: crate::InstallCaches {
                logged_methods: &logged_methods,
                swap_lock: None,
                git_source_cache: &pnpm_git_fetcher::GitSourceCache::default(),
                materialized_graph: std::sync::Arc::default(),
                dir_clone_cache: None,
            },

            linker: crate::ModuleLinkerContext {
                layout: &layout,
                kind: NodeLinker::Isolated,
                bin_options: &pnpm_cmd_shim::LinkBinsOptions::default(),
            },
            config,
            workspace_root: &workspace_root,
            requester: &requester,

            allow_build_policy: &allow_build_policy,
        },

        entries: LockfileEntries { packages: Some(&packages), snapshots: Some(&snapshots) },
        current_entries: LockfileEntries::default(),
        importers: &HashMap::new(),

        dir_clone_cache: None,

        link_concurrency_probe: Some(&probe),
    }
    .run::<SilentReporter>()
    .await
    .expect("global-virtual-store creation should succeed from the mem cache");

    drop(store_index_writer);
    writer_task.await.expect("join store-index writer").expect("flush store-index writer");

    assert_eq!(
        probe.total_entered(),
        2,
        "three snapshots over two unique slot directories must run exactly two link tasks",
    );
    let shared_manifest = layout
        .slot_dir(&key("shared", "1.0.0"))
        .join("node_modules")
        .join("shared")
        .join("package.json");
    assert!(shared_manifest.is_file(), "the shared slot must be materialized: {shared_manifest:?}");
}
/// `Git` resolutions go through the warm batch under a
/// `gitHostedStoreIndexKey`-shaped key (`pkg_id\tbuilt|not-built`),
/// not under the integrity-based key. This is the read-side mirror
/// of what both fetchers write at install time, a drift between
/// the two would silently degrade every git-hosted re-install to
/// the cold path.
#[test]
fn snapshot_cache_key_for_git_resolution_uses_git_hosted_key() {
    let pkg = key("ts-pipe-compose", "0.2.1");
    let packages = HashMap::from([(pkg.clone(), git_metadata())]);

    let received = snapshot_cache_key(&pkg, &packages, false, &host_platform_selector())
        .expect("snapshot_cache_key must not error");
    assert_eq!(
        received.value,
        Some(format!("{pkg}\tbuilt")),
        "git resolutions must route through gitHostedStoreIndexKey",
    );
    assert!(received.is_git_hosted);
}
#[test]
fn snapshot_cache_key_for_git_hosted_tarball_uses_git_hosted_key() {
    let pkg = key("foo", "1.0.0");
    let packages = HashMap::from([(pkg.clone(), git_hosted_tarball_metadata())]);

    let received = snapshot_cache_key(&pkg, &packages, false, &host_platform_selector())
        .expect("snapshot_cache_key must not error");
    assert_eq!(
        received.value,
        Some(format!("{pkg}\tbuilt")),
        "git-hosted tarball resolutions must route through gitHostedStoreIndexKey",
    );
    assert!(received.is_git_hosted);
}
/// A plain remote tarball with no `integrity` is refused when the
/// fetch path reaches it, so it gets no warm key: the git-hosted key
/// shape `pickStoreIndexKey` would hand it is shared with every
/// package of the same id, and a row sitting there would materialize
/// the snapshot without the refusal ever running.
#[test]
fn snapshot_cache_key_for_a_refused_tarball_is_absent() {
    let pkg = key("foo", "1.0.0");
    let packages = HashMap::from([(pkg.clone(), tarball_metadata_without_integrity())]);

    let received = snapshot_cache_key(&pkg, &packages, false, &host_platform_selector())
        .expect("snapshot_cache_key must not error");
    assert_eq!(received.value, None, "a tarball the fetch path refuses must not warm-hit");
    assert!(!received.is_git_hosted);
}
/// Hash-equal peer variants of a directory dependency collapse into
/// one group, with the obsolete-alias cleanup covering both variants'
/// recorded removals.
#[test]
fn group_slots_by_dir_collapses_hash_equal_peer_variants() {
    let plain: PackageKey = "comp@file:packages/comp".parse().expect("parse plain key");
    let peered: PackageKey =
        "comp@file:packages/comp(peer@1.0.0)".parse().expect("parse peered key");

    let mut snapshots = HashMap::new();
    snapshots.insert(plain.clone(), SnapshotEntry::default());
    snapshots.insert(peered.clone(), SnapshotEntry::default());
    let mut packages = HashMap::new();
    packages.insert(plain.clone(), directory_metadata("packages/comp"));

    let layout = gvs_layout(&snapshots, &packages, std::path::Path::new("/home/user/project"));
    assert_eq!(
        layout.slot_dir(&plain),
        layout.slot_dir(&peered),
        "precondition: hash-equal variants must resolve to one slot",
    );

    let snapshot = SnapshotEntry::default();
    let cas_paths = HashMap::new();
    let removed_plain = [name("dropped-a")];
    let removed_peered = [name("dropped-a"), name("dropped-b")];
    let slots = [
        slot_link(&plain, &snapshot, &cas_paths, &removed_plain),
        slot_link(&peered, &snapshot, &cas_paths, &removed_peered),
    ];

    let groups = crate::create_virtual_store::slot_linking::group_slots_by_dir(&slots, &layout);

    assert_eq!(groups.len(), 1, "hash-equal variants must share one link task");
    assert_eq!(groups[0].duplicates.len(), 1);
    let mut merged: Vec<String> = groups[0]
        .removed_aliases()
        .iter()
        .map(PkgName::to_string)
        .collect();
    merged.sort();
    assert_eq!(
        merged,
        vec!["dropped-a".to_string(), "dropped-b".to_string()],
        "cleanup must cover aliases recorded against either variant",
    );
}
/// Peer variants whose subtrees differ hash to different slots and must
/// keep their own link tasks.
#[test]
fn group_slots_by_dir_keeps_diverging_peer_variants_apart() {
    let plain: PackageKey = "comp@file:packages/comp".parse().expect("parse plain key");
    let peered: PackageKey =
        "comp@file:packages/comp(peer@1.0.0)".parse().expect("parse peered key");
    let child: PackageKey = key("leaf", "1.0.0");

    let mut snapshots = HashMap::new();
    snapshots.insert(plain.clone(), SnapshotEntry::default());
    // The peered variant resolves an extra child, so its recursive
    // hash (and therefore its slot) must diverge from the plain one.
    snapshots.insert(peered.clone(), snapshot_with_dep("leaf", "1.0.0"));
    snapshots.insert(child.clone(), SnapshotEntry::default());
    let mut packages = HashMap::new();
    packages.insert(plain.clone(), directory_metadata("packages/comp"));
    packages.insert(child, metadata_with_integrity(DUMMY_SHA512));

    let layout = gvs_layout(&snapshots, &packages, std::path::Path::new("/home/user/project"));
    assert_ne!(
        layout.slot_dir(&plain),
        layout.slot_dir(&peered),
        "precondition: diverging subtrees must resolve to distinct slots",
    );

    let snapshot = SnapshotEntry::default();
    let cas_paths = HashMap::new();
    let slots = [
        slot_link(&plain, &snapshot, &cas_paths, &[]),
        slot_link(&peered, &snapshot, &cas_paths, &[]),
    ];

    let groups = crate::create_virtual_store::slot_linking::group_slots_by_dir(&slots, &layout);

    assert_eq!(groups.len(), 2, "distinct slots must keep distinct link tasks");
    assert!(groups.iter().all(|group| group.duplicates.is_empty()));
    assert!(groups.iter().all(|group| group.merged_removed_aliases.is_none()));
}
/// Without the global virtual store, `slot_dir` embeds the full
/// peer-suffixed key, so grouping never merges anything and the link
/// pass matches the ungrouped behavior exactly.
#[test]
fn group_slots_by_dir_is_identity_without_gvs() {
    let plain: PackageKey = "comp@file:packages/comp".parse().expect("parse plain key");
    let peered: PackageKey =
        "comp@file:packages/comp(peer@1.0.0)".parse().expect("parse peered key");

    let mut config = pnpm_config::Config::new();
    config.enable_global_virtual_store = false;
    config.install_state_dir = std::path::PathBuf::from("/tmp/proj/node_modules/.pnpm");
    let config = config.leak();
    let layout = crate::VirtualStoreLayout::new(config, None, None, None, None, None);

    let snapshot = SnapshotEntry::default();
    let cas_paths = HashMap::new();
    let slots = [
        slot_link(&plain, &snapshot, &cas_paths, &[]),
        slot_link(&peered, &snapshot, &cas_paths, &[]),
    ];

    let groups = crate::create_virtual_store::slot_linking::group_slots_by_dir(&slots, &layout);

    assert_eq!(groups.len(), 2, "non-GVS slots are unique per key; nothing may merge");
    assert!(groups.iter().all(|group| group.duplicates.is_empty()));
}

/// An `integrity` with no hash pins nothing, so the fetch path refuses the
/// tarball as it refuses one with no `integrity`, and it gets no warm key.
#[test]
fn snapshot_cache_key_for_a_tarball_with_an_empty_integrity_is_absent() {
    let pkg = key("foo", "1.0.0");
    let mut metadata = tarball_metadata_without_integrity();
    let pnpm_lockfile::LockfileResolution::Tarball(tarball) = &mut metadata.resolution else {
        panic!("the fixture is a tarball resolution");
    };
    tarball.integrity = Some(ssri::Integrity { hashes: Vec::new() });
    let packages = HashMap::from([(pkg.clone(), metadata)]);

    let received = snapshot_cache_key(&pkg, &packages, false, &crate::host_platform_selector())
        .expect("snapshot_cache_key must not error");
    assert_eq!(received.value, None);
}
