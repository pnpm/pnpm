use super::{
    super::{
        host_platform_selector,
        runtime_platform_selector,
    },
    build_runtime_tarball_fixture,
    leaked_offline_config,
};
use crate::install_package_by_snapshot::runtime::{
    binary_variant_for_host,
    runtime_platform_of,
    synthesize_runtime_manifest_bytes,
};
use pnpm_lockfile::{
    BinaryArchive,
    BinaryResolution,
    BinarySpec,
    LockfileResolution,
    PackageKey,
    PlatformAssetResolution,
    PlatformAssetTarget,
    PlatformSelector,
    VariationsResolution,
};
use pnpm_package_is_installable::{
    ArchitectureAxes,
    SupportedArchitectures,
};
use pretty_assertions::assert_eq;

#[test]
fn runtime_platform_selector_falls_back_to_the_first_configured_target_the_host_is_absent_from() {
    let supported = SupportedArchitectures::Axes(ArchitectureAxes {
        os: Some(vec!["freebsd".to_string(), "openbsd".to_string()]),
        cpu: Some(vec!["ppc64".to_string(), "s390x".to_string()]),
        libc: Some(vec!["current".to_string(), "musl".to_string()]),
    });

    let selector = runtime_platform_selector(Some(&supported));

    assert_eq!(selector.os, "freebsd");
    assert_eq!(selector.cpu, "ppc64");
    assert_eq!(selector.libc, host_platform_selector().libc);
}
#[test]
fn runtime_platform_selector_prefers_the_host_over_the_other_configured_targets() {
    let host = host_platform_selector();
    let supported = SupportedArchitectures::Axes(ArchitectureAxes {
        os: Some(vec!["freebsd".to_string(), host.os.clone()]),
        cpu: Some(vec!["ppc64".to_string(), host.cpu.clone()]),
        libc: None,
    });

    let selector = runtime_platform_selector(Some(&supported));

    assert_eq!(selector, host);
}
#[test]
fn runtime_platform_selector_expands_current_to_the_host() {
    let supported = SupportedArchitectures::Axes(ArchitectureAxes {
        os: Some(vec!["freebsd".to_string(), "current".to_string()]),
        cpu: Some(vec!["current".to_string()]),
        libc: Some(vec!["current".to_string()]),
    });

    let selector = runtime_platform_selector(Some(&supported));

    assert_eq!(selector, host_platform_selector());
}
/// An archive is built for a whole platform, so a list picks one of the
/// platforms it names where the axes above pick a value of each axis.
#[test]
fn runtime_platform_selector_takes_the_first_platform_the_list_names() {
    let supported = SupportedArchitectures::Platforms(vec!["linux-ppc64le-musl".parse().unwrap()]);

    let selector = runtime_platform_selector(Some(&supported));

    assert_eq!(selector.os, "linux");
    assert_eq!(selector.cpu, "ppc64");
    assert_eq!(selector.libc.as_deref(), Some("musl"));
}

/// An archive built for another platform cannot run here, so a list that
/// names this machine asks for this machine's own.
#[test]
fn runtime_platform_selector_prefers_the_host_among_the_platforms_a_list_names() {
    let host = host_platform_selector();
    let listed = format!(
        "{}-{}{}",
        host.os,
        host.cpu,
        host.libc
            .as_deref()
            .map_or_default(|libc| format!("-{libc}")),
    );
    let supported = SupportedArchitectures::Platforms(vec![
        "linux-ppc64le-musl".parse().unwrap(),
        listed
            .parse()
            .unwrap_or_else(|error| panic!("{listed}: {error}")),
    ]);

    let selector = runtime_platform_selector(Some(&supported));

    assert_eq!(selector, host);
}

/// A host whose C library could not be read is not a reason to install
/// an archive for a platform nobody named.
#[test]
fn runtime_platform_selector_stays_among_the_platforms_named() {
    let host = PlatformSelector { os: "linux".to_string(), cpu: "x64".to_string(), libc: None };
    let platforms = vec!["linux-x64-musl".parse().unwrap()];

    assert_eq!(
        runtime_platform_of(&platforms, host),
        PlatformSelector {
            os: "linux".to_string(),
            cpu: "x64".to_string(),
            libc: Some("musl".to_string()),
        },
    );
}

/// `current` is this machine whichever platform it is listed beside.
#[test]
fn runtime_platform_selector_reads_current_in_a_list_as_the_host() {
    let supported = SupportedArchitectures::Platforms(vec![
        "linux-ppc64le-musl".parse().unwrap(),
        "current".parse().unwrap(),
    ]);

    let selector = runtime_platform_selector(Some(&supported));

    assert_eq!(selector, host_platform_selector());
}

fn node_archive(name: &str) -> BinaryResolution {
    BinaryResolution {
        url: format!("https://nodejs.org/dist/v22.0.0/node-v22.0.0-{name}.tar.gz"),
        integrity: "sha512-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa==".parse().expect("parse integrity"),
        bin: BinarySpec::Single("bin/node".to_string()),
        archive: BinaryArchive::Tarball,
        prefix: None,
    }
}

/// Node.js 22's Linux x64 and POWER musl archives, as the lockfile names
/// their CPUs.
fn node_linux_variations() -> VariationsResolution {
    let variant = |name: &str, cpu: &str, libc: Option<&str>| PlatformAssetResolution {
        resolution: LockfileResolution::Binary(node_archive(name)),
        targets: vec![PlatformAssetTarget {
            os: "linux".to_string(),
            cpu: cpu.to_string(),
            libc: libc.map(str::to_string),
        }],
    };
    VariationsResolution {
        variants: vec![
            variant("linux-x64", "x64", None),
            variant("linux-ppc64le-musl", "ppc64le", Some("musl")),
        ],
    }
}

fn node_for_listed_platform(platform: &str) -> Result<String, String> {
    let key: PackageKey = "node@22.0.0".parse().expect("parse node key");
    let supported = SupportedArchitectures::Platforms(vec![platform.parse().unwrap()]);
    binary_variant_for_host(
        &node_linux_variations(),
        &key,
        &runtime_platform_selector(Some(&supported)),
    )
    .map(|binary| binary.url.clone())
    .map_err(|error| error.to_string())
}

/// The lockfile names a Node.js archive's CPU as nodejs.org does, which
/// for POWER is not the name the host selector uses.
#[test]
fn a_nodejs_archive_is_picked_for_the_platform_a_list_names() {
    assert_eq!(
        node_for_listed_platform("linux-ppc64le-musl"),
        Ok(node_archive("linux-ppc64le-musl").url),
    );
}

/// nodejs.org publishes no big-endian POWER build, and a little-endian one
/// cannot run there.
#[test]
fn no_nodejs_archive_is_picked_for_big_endian_power() {
    assert!(node_for_listed_platform("linux-ppc64be-musl").is_err());
}

#[test]
fn synthesize_runtime_manifest_emits_name_version_and_bin_single() {
    let key: PackageKey = "node@22.0.0".parse().expect("parse node key");
    let binary = BinaryResolution {
        url: "https://nodejs.org/dist/v22.0.0/node-v22.0.0-darwin-arm64.tar.gz".to_string(),
        integrity: "sha512-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa==".parse().expect("parse integrity"),
        bin: BinarySpec::Single("bin/node".to_string()),
        archive: BinaryArchive::Tarball,
        prefix: None,
    };

    let bytes = synthesize_runtime_manifest_bytes(&key, &binary)
        .expect("synth must succeed for a well-formed BinarySpec::Single");
    let parsed: serde_json::Value =
        serde_json::from_slice(&bytes).expect("synth bytes must round-trip through serde_json");

    dbg!(&parsed);
    assert_eq!(parsed["name"], "node");
    assert_eq!(parsed["version"], "22.0.0");
    // pnpm's bin resolver treats `bin: "bin/node"` as "one binary,
    // named after the package", so the shim is
    // `<modules_dir>/.bin/node` → `<slot>/bin/node`.
    assert_eq!(parsed["bin"], "bin/node");
    assert!(parsed.get("license").is_none());
}
#[test]
fn synthesize_runtime_manifest_emits_name_version_and_bin_map() {
    let key: PackageKey = "node@22.0.0".parse().expect("parse node key");
    let mut bin_map = std::collections::BTreeMap::new();
    bin_map.insert("node".to_string(), "bin/node".to_string());
    bin_map.insert("node-mips".to_string(), "bin/node-mips".to_string());
    let binary = BinaryResolution {
        url: "https://nodejs.org/dist/v22.0.0/node-v22.0.0-darwin-arm64.tar.gz".to_string(),
        integrity: "sha512-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa==".parse().expect("parse integrity"),
        bin: BinarySpec::Map(bin_map),
        archive: BinaryArchive::Tarball,
        prefix: None,
    };

    let bytes = synthesize_runtime_manifest_bytes(&key, &binary)
        .expect("synth must succeed for a well-formed BinarySpec::Map");
    let parsed: serde_json::Value =
        serde_json::from_slice(&bytes).expect("synth bytes must round-trip");

    dbg!(&parsed);
    assert_eq!(parsed["name"], "node");
    assert_eq!(parsed["version"], "22.0.0");
    // pnpm's bin resolver creates one shim per entry under
    // `<modules_dir>/.bin/<bin_name>`.
    assert_eq!(parsed["bin"]["node"], "bin/node");
    assert_eq!(parsed["bin"]["node-mips"], "bin/node-mips");
}
/// Future runtime entries could conceivably ship scoped (e.g.
/// `@deno/runtime`) so pin the shape now rather than catch it later.
#[test]
fn synthesize_runtime_manifest_preserves_scoped_name() {
    let key: PackageKey = "@foo/bar@runtime:1.2.3".parse().expect("parse scoped key");
    let binary = BinaryResolution {
        url: "https://example.test/foo-bar-1.2.3.tar.gz".to_string(),
        integrity: "sha512-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa==".parse().expect("parse integrity"),
        bin: BinarySpec::Single("bin/bar".to_string()),
        archive: BinaryArchive::Tarball,
        prefix: None,
    };

    let bytes = synthesize_runtime_manifest_bytes(&key, &binary).expect("synth must succeed");
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).expect("round-trip");

    assert!(parsed.get("license").is_none());
    assert_eq!(parsed["name"], "@foo/bar");
    assert_eq!(parsed["version"], "1.2.3");
}
/// End-to-end regression for the CI failure on pnpm/pnpm#12811, mirroring
/// the core of `installing/deps-installer/test/install/nodeRuntime.ts:209`
/// (`installing Node.js runtime`): a cold install, then `rimraf
/// node_modules` + an offline reinstall. A runtime archive ships no
/// `package.json`, so pacquet synthesizes one, and it must be baked into
/// the persisted store-index row rather than only this install's
/// `cas_paths`: a warm install materializes the runtime straight from that
/// row and never re-runs `fetch_binary_resolution_to_cas`, so a row that
/// omits the `package.json` file and bundled `manifest` yields a
/// manifest-less slot and makes `pnpm dlx node@runtime:<v>` fail in
/// `getBinName` with `dlx_read_manifest`.
#[tokio::test]
async fn installing_a_runtime_persists_the_synthesized_manifest_into_the_store_index_row() {
    assert_runtime_offline_reinstall(None).await;
}

#[tokio::test]
async fn offline_reinstall_takes_over_a_runtime_row_under_an_earlier_key() {
    for key in [
        LegacyRuntimeKey::WithoutLayout,
        LegacyRuntimeKey::Manifest,
        LegacyRuntimeKey::ManifestBesideUnusableCurrentRow,
        LegacyRuntimeKey::Plain,
    ] {
        assert_runtime_offline_reinstall(Some(key)).await;
    }
}

#[tokio::test]
async fn frozen_runtime_cache_reuses_its_seeded_manifest() {
    assert_runtime_offline_reinstall(Some(LegacyRuntimeKey::FrozenManifest)).await;
}

#[derive(Clone, Copy)]
enum LegacyRuntimeKey {
    /// The current manifest, under the key from before it named a layout.
    WithoutLayout,
    Manifest,
    /// The row under the current key is still there, without the
    /// `package.json` it names.
    ManifestBesideUnusableCurrentRow,
    Plain,
    FrozenManifest,
}

async fn assert_runtime_offline_reinstall(legacy_key: Option<LegacyRuntimeKey>) {
    use pnpm_store_dir::{
        SharedVerifiedFilesCache,
        StoreIndex,
        StoreIndexWriter,
    };
    use std::sync::atomic::AtomicU8;

    let archive_tmp = tempfile::tempdir().expect("tempdir");
    let tarball_path = archive_tmp.path().join("node-fixture.tar.gz");
    let tarball_bytes = build_runtime_tarball_fixture();
    std::fs::write(&tarball_path, &tarball_bytes).expect("write the fixture tarball");
    let integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha512)
        .chain(&tarball_bytes)
        .result();

    let store_tmp = tempfile::tempdir().expect("tempdir");
    // `offline: true` is safe, a `file:` URL bypasses the offline gate,
    // and it guarantees the install never reaches the network.
    let config = leaked_offline_config("https://registry.test", store_tmp.path());
    let (writer, writer_task) = StoreIndexWriter::spawn(&config.store_dir);

    let package_key: PackageKey = "node@runtime:22.0.0".parse().expect("parse runtime key");
    let metadata = pnpm_lockfile::PackageMetadata {
        specifiers: None,
        resolution: LockfileResolution::Binary(BinaryResolution {
            url: format!("file:{}", tarball_path.display()),
            integrity: integrity.clone(),
            bin: BinarySpec::Map(std::collections::BTreeMap::from([(
                "node".to_string(),
                "bin/node".to_string(),
            )])),
            archive: BinaryArchive::Tarball,
            prefix: None,
        }),
        version: Some("22.0.0".to_string()),
        has_bin: Some(true),
        engines: None,
        cpu: None,
        os: None,
        libc: None,
        deprecated: None,
        prepare: None,
        bundled_dependencies: None,
        peer_dependencies: None,
        peer_dependencies_meta: None,
    };
    let snapshot = pnpm_lockfile::SnapshotEntry::default();
    let layout = crate::VirtualStoreLayout::legacy(store_tmp.path().join("vstore"), 120);
    let allow_build_policy = crate::AllowBuildPolicy::new(
        std::collections::HashSet::default(),
        std::collections::HashSet::default(),
        false,
    );
    let skipped = crate::SkippedSnapshots::new();
    let logged_methods = AtomicU8::new(0);
    let verified_files_cache = pnpm_store_dir::SharedVerifiedFilesCache::default();

    // Cold install: fetch the fixture, synthesize the manifest, queue the row.
    let cold_cas_paths = super::super::InstallPackageBySnapshot {
        fetching: crate::SnapshotFetchContext {
            http_client: &pnpm_network::ThrottledClient::default(),
            store_index: None,
            store_index_writer: Some(&writer),
            prefetched_cas_paths: None,
            tarball_mem_cache: None,
            progress_reported: None,
            verified_files_cache: &verified_files_cache,
            custom_fetcher_session: None,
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
                kind: pnpm_config::NodeLinker::Hoisted,
                bin_options: &pnpm_cmd_shim::LinkBinsOptions::default(),
            },
            config,
            workspace_root: store_tmp.path(),
            requester: "/project",

            allow_build_policy: &allow_build_policy,
        },

        skipped: &skipped,
        include_optional_dependencies: true,
        runtime_platform_selector: &host_platform_selector(),

        defer_link: false,
        link_concurrency_probe: None,
    }
    .run::<pnpm_reporter::SilentReporter>(&package_key, &metadata, &snapshot)
    .await
    .expect("cold runtime install");
    assert!(
        cold_cas_paths.cas_paths.contains_key("package.json"),
        "the cold slot gets the manifest",
    );

    // Flush the store-index writer so the row is durable before read-back.
    drop(writer);
    writer_task.await.expect("join the writer task").expect("flush the store index");

    // The persisted row must carry the synthesized `package.json` in both
    // its `files` map and its bundled `manifest`; this is the copy a warm
    // materialization reads back.
    let LockfileResolution::Binary(binary) = &metadata.resolution else {
        unreachable!("the fixture uses a binary resolution")
    };
    let index_key =
        crate::install_package_by_snapshot::runtime::binary_store_index_key(&package_key, binary)
            .expect("the key of the runtime row");
    let row = StoreIndex::open_in(&config.store_dir)
        .expect("open the store index")
        .get(&index_key)
        .expect("read the runtime row")
        .expect("the runtime row was persisted");
    assert!(row.files.contains_key("package.json"), "the row records the synthesized package.json");
    let manifest = row.manifest.as_ref().expect("the row records a bundled manifest");
    assert_eq!(
        manifest
            .get("bin")
            .and_then(|bin| bin.get("node"))
            .and_then(serde_json::Value::as_str),
        Some("bin/node"),
        "the bundled manifest carries the runtime bin",
    );

    if let Some(legacy_key) = legacy_key {
        let current = synthesize_runtime_manifest_bytes(&package_key, binary)
            .expect("synthesize the runtime manifest");
        let previous = serde_json::to_vec(&serde_json::json!({
            "name": "node", "version": "22.0.0", "bin": { "node": "bin/node" },
        }))
        .unwrap();
        let without_layout = |manifest: &[u8]| {
            pnpm_tarball::store_index_key_without_layout(
                manifest,
                &integrity.to_string(),
                &package_key.pkg_id(),
            )
        };
        // The key an earlier pnpm filed the row under, and the `package.json`
        // it generated into the row when that is not the current one.
        let (earlier_key, generated) = match legacy_key {
            LegacyRuntimeKey::WithoutLayout => (without_layout(&current), None),
            LegacyRuntimeKey::Manifest
            | LegacyRuntimeKey::ManifestBesideUnusableCurrentRow
            | LegacyRuntimeKey::FrozenManifest => (without_layout(&previous), Some(&previous)),
            LegacyRuntimeKey::Plain => (
                pnpm_store_dir::store_index_key(&integrity.to_string(), &package_key.pkg_id()),
                Some(&previous),
            ),
        };
        let mut earlier_row = row;
        if let Some(generated) = generated {
            let written = config.store_dir.write_cas_file(generated, false).unwrap();
            earlier_row.files.insert("package.json".into(), written.index_entry(0o644, None));
            std::fs::remove_file(&cold_cas_paths.cas_paths["package.json"]).unwrap();
        }
        let mut index = StoreIndex::open_in(&config.store_dir).unwrap();
        index.set(&earlier_key, &earlier_row).unwrap();
        if !matches!(legacy_key, LegacyRuntimeKey::ManifestBesideUnusableCurrentRow) {
            index
                .delete_many(std::slice::from_ref(&index_key))
                .unwrap();
        }
    }

    // Warm reinstall, nodeRuntime.ts's `rimraf node_modules` + offline
    // reinstall. Delete the archive so the store is the only possible
    // source, then materialize straight from the persisted row; the slot's
    // `package.json` can come only from that row.
    std::fs::remove_file(&tarball_path).expect("remove the fixture so only the store can serve");
    let warm_index = StoreIndex::shared_readonly_in(&config.store_dir);
    let warm_verified = SharedVerifiedFilesCache::default();
    let warm_logged = AtomicU8::new(0);
    let frozen = matches!(legacy_key, Some(LegacyRuntimeKey::FrozenManifest));
    let (warm_writer, warm_task) =
        StoreIndexWriter::spawn_for(&config.store_dir, frozen, config.store_index_format);

    let warm_cas_paths = super::super::InstallPackageBySnapshot {
        fetching: crate::SnapshotFetchContext {
            http_client: &pnpm_network::ThrottledClient::default(),
            store_index: warm_index.as_ref(),
            store_index_writer: Some(&warm_writer),
            prefetched_cas_paths: None,
            tarball_mem_cache: None,
            progress_reported: None,
            verified_files_cache: &warm_verified,
            custom_fetcher_session: None,
        },
        ctx: &crate::InstallContext {
            caches: crate::InstallCaches {
                logged_methods: &warm_logged,
                swap_lock: None,
                git_source_cache: &pnpm_git_fetcher::GitSourceCache::default(),
                materialized_graph: std::sync::Arc::default(),
                dir_clone_cache: None,
            },

            linker: crate::ModuleLinkerContext {
                layout: &layout,
                kind: pnpm_config::NodeLinker::Hoisted,
                bin_options: &pnpm_cmd_shim::LinkBinsOptions::default(),
            },
            config,
            workspace_root: store_tmp.path(),
            requester: "/project",

            allow_build_policy: &allow_build_policy,
            // Deliberately not the cold run's counter: the assertion
            // below is that the warm path logs its import method on its
            // own.
        },

        skipped: &skipped,
        include_optional_dependencies: true,
        runtime_platform_selector: &host_platform_selector(),

        defer_link: false,
        link_concurrency_probe: None,
    }
    .run::<pnpm_reporter::SilentReporter>(&package_key, &metadata, &snapshot)
    .await
    .expect("warm runtime reinstall reads the store, not the network");
    let installed: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&warm_cas_paths.cas_paths["package.json"]).unwrap())
            .unwrap();
    drop(warm_writer);
    warm_task.await.unwrap().unwrap();
    if frozen {
        assert!(installed.get("license").is_none());
        assert!(!cold_cas_paths.cas_paths["package.json"].exists());
    } else {
        assert_eq!(installed["license"], "MIT");
        assert!(
            StoreIndex::open_in(&config.store_dir)
                .unwrap()
                .get(&index_key)
                .unwrap()
                .is_some(),
        );
    }

    assert!(
        warm_cas_paths.cas_paths.contains_key("package.json"),
        "the warm reinstall re-materializes the manifest from the persisted row",
    );

    drop((store_tmp, archive_tmp));
}

/// A binary whose lockfile `integrity` is empty pins nothing, and a binary
/// has no unverified fetch, so it is refused even when the bytes are
/// already in the memory cache.
#[tokio::test]
async fn fetch_binary_resolution_to_cas_refuses_an_integrity_that_holds_no_hash() {
    let store_tmp = tempfile::tempdir().unwrap();
    let config = leaked_offline_config("https://registry.test", store_tmp.path());
    let (writer, writer_task) = pnpm_store_dir::StoreIndexWriter::spawn(&config.store_dir);
    let http_client = pnpm_network::ThrottledClient::default();
    let verified_files_cache = pnpm_store_dir::SharedVerifiedFilesCache::default();
    let download = pnpm_tarball::IngestTarballToStore {
        fetching: pnpm_tarball::ArchiveFetchOptions {
            http_client: &http_client,
            retry_opts: config.retry_opts(),
            offline: true,
            tar_limits: pnpm_tarball::TarLimits::default(),
            auth_headers: &config.auth_headers,
        },
        package: pnpm_tarball::TarballPackage {
            integrity_kind: pnpm_tarball::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: "",
            id: "tool@aqua:acme/tool@1.0.0",
        },
        store: pnpm_tarball::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(&config.store_dir),
            index: None,
            index_writer: Some(std::sync::Arc::clone(&writer)),
            prefetched_cas_paths: None,
            verify_integrity: true,
            strict_pkg_content_check: false,
            verified_files_cache,
        },
        requester: "/project",
        ignore_file_pattern: None,
        progress_reported: None,
        store_projection: pnpm_tarball::ArchiveStoreProjection::RawArchive,
    };

    let mem_cache = pnpm_tarball::MemCache::new();
    let package_key: PackageKey = "tool@aqua:acme/tool@1.0.0".parse().unwrap();
    let empty_integrity: ssri::Integrity = "".parse().unwrap();
    let url = "https://example.invalid/tool";
    mem_cache.insert_binary_download(url, &empty_integrity, b"#!/bin/sh\necho ok\n".to_vec());
    let binary = BinaryResolution {
        archive: BinaryArchive::File,
        url: url.to_string(),
        integrity: empty_integrity,
        bin: BinarySpec::Single("bin/tool".to_string()),
        prefix: None,
    };
    let err = crate::install_package_by_snapshot::runtime::fetch_binary_resolution_to_cas::<
        pnpm_reporter::SilentReporter,
    >(&binary, &download, &package_key, None, Some(&mem_cache))
    .await
    .expect_err("a binary pinned by no hash must be refused");
    assert!(
        matches!(
            &err,
            crate::InstallPackageBySnapshotError::MissingTarballIntegrity { package_key }
                if package_key == "tool@aqua:acme/tool@1.0.0"
        ),
        "expected MissingTarballIntegrity, got {err:?}",
    );

    drop(download);
    drop(writer);
    writer_task.await.unwrap().unwrap();
}

#[tokio::test]
async fn fetch_binary_resolution_to_cas_refuses_an_integrity_that_holds_no_hash() {
    let store_tmp = tempfile::tempdir().unwrap();
    let config = leaked_offline_config("https://registry.test", store_tmp.path());
    let (writer, writer_task) = pnpm_store_dir::StoreIndexWriter::spawn(&config.store_dir);
    let http_client = pnpm_network::ThrottledClient::default();
    let verified_files_cache = pnpm_store_dir::SharedVerifiedFilesCache::default();
    let download = pnpm_tarball::IngestTarballToStore {
        fetching: pnpm_tarball::ArchiveFetchOptions {
            http_client: &http_client,
            retry_opts: config.retry_opts(),
            offline: true,
            tar_limits: pnpm_tarball::TarLimits::default(),
            auth_headers: &config.auth_headers,
        },
        package: pnpm_tarball::TarballPackage {
            integrity_kind: pnpm_tarball::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: "",
            id: "tool@aqua:acme/tool@1.0.0",
        },
        store: pnpm_tarball::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(&config.store_dir),
            index: None,
            index_writer: Some(std::sync::Arc::clone(&writer)),
            prefetched_cas_paths: None,
            verify_integrity: true,
            strict_pkg_content_check: false,
            verified_files_cache,
        },
        requester: "/project",
        ignore_file_pattern: None,
        progress_reported: None,
        store_projection: pnpm_tarball::ArchiveStoreProjection::RawArchive,
    };

    let mem_cache = pnpm_tarball::MemCache::new();
    let package_key: PackageKey = "tool@aqua:acme/tool@1.0.0".parse().unwrap();
    let empty_integrity: ssri::Integrity = "".parse().unwrap();
    let url = "https://example.invalid/tool";
    mem_cache.insert_binary_download(url, &empty_integrity, b"#!/bin/sh\necho ok\n".to_vec());
    let binary = BinaryResolution {
        archive: BinaryArchive::File,
        url: url.to_string(),
        integrity: empty_integrity,
        bin: BinarySpec::Single("bin/tool".to_string()),
        prefix: None,
    };
    let err = crate::install_package_by_snapshot::runtime::fetch_binary_resolution_to_cas::<
        pnpm_reporter::SilentReporter,
    >(&binary, &download, &package_key, None, Some(&mem_cache))
    .await
    .expect_err("an integrity that holds no hash is refused");
    assert!(
        matches!(
            &err,
            crate::InstallPackageBySnapshotError::MissingTarballIntegrity { package_key }
                if package_key == "tool@aqua:acme/tool@1.0.0"
        ),
        "expected MissingTarballIntegrity, got {err:?}",
    );

    drop(download);
    drop(writer);
    writer_task.await.unwrap().unwrap();
}

#[tokio::test]
async fn fetch_binary_resolution_to_cas_reuses_mem_cache_and_rejects_mismatch() {
    let store_tmp = tempfile::tempdir().unwrap();
    let config = leaked_offline_config("https://registry.test", store_tmp.path());
    let (writer, writer_task) = pnpm_store_dir::StoreIndexWriter::spawn(&config.store_dir);
    let http_client = pnpm_network::ThrottledClient::default();
    let verified_files_cache = pnpm_store_dir::SharedVerifiedFilesCache::default();
    let download = pnpm_tarball::IngestTarballToStore {
        fetching: pnpm_tarball::ArchiveFetchOptions {
            http_client: &http_client,
            retry_opts: config.retry_opts(),
            offline: true,
            tar_limits: pnpm_tarball::TarLimits::default(),
            auth_headers: &config.auth_headers,
        },
        package: pnpm_tarball::TarballPackage {
            integrity_kind: pnpm_tarball::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: "",
            id: "tool@aqua:acme/tool@1.0.0",
        },
        store: pnpm_tarball::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(&config.store_dir),
            index: None,
            index_writer: Some(std::sync::Arc::clone(&writer)),
            prefetched_cas_paths: None,
            verify_integrity: true,
            strict_pkg_content_check: false,
            verified_files_cache,
        },
        requester: "/project",
        ignore_file_pattern: None,
        progress_reported: None,
        store_projection: pnpm_tarball::ArchiveStoreProjection::RawArchive,
    };

    let mem_cache = pnpm_tarball::MemCache::new();
    let package_key: PackageKey = "tool@aqua:acme/tool@1.0.0".parse().unwrap();

    // Single-file binary served from MemCache without hitting the network.
    let file_bytes = b"#!/bin/sh\necho ok\n".to_vec();
    let file_integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha256)
        .chain(&file_bytes)
        .result();
    let file_url = "https://example.invalid/tool";
    mem_cache.insert_binary_download(file_url, &file_integrity, file_bytes);
    let file_binary = BinaryResolution {
        archive: BinaryArchive::File,
        url: file_url.to_string(),
        integrity: file_integrity.clone(),
        bin: BinarySpec::Single("bin/tool".to_string()),
        prefix: None,
    };
    let file_paths = crate::install_package_by_snapshot::runtime::fetch_binary_resolution_to_cas::<
        pnpm_reporter::SilentReporter,
    >(&file_binary, &download, &package_key, None, Some(&mem_cache))
    .await
    .expect("single-file binary should ingest from MemCache");
    assert!(file_paths.contains_key("bin/tool"));
    assert!(file_paths.contains_key("package.json"));

    let gz_bytes = {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, b"gzipped-bin").unwrap();
        encoder.finish().unwrap()
    };
    let gz_integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha256)
        .chain(&gz_bytes)
        .result();
    let gz_url = "https://example.invalid/tool.gz";
    mem_cache.insert_binary_download(gz_url, &gz_integrity, gz_bytes);
    let gz_binary = BinaryResolution {
        archive: BinaryArchive::Gz,
        url: gz_url.to_string(),
        integrity: gz_integrity,
        bin: BinarySpec::Single("bin/tool".to_string()),
        prefix: None,
    };
    let gz_paths = crate::install_package_by_snapshot::runtime::fetch_binary_resolution_to_cas::<
        pnpm_reporter::SilentReporter,
    >(&gz_binary, &download, &package_key, None, Some(&mem_cache))
    .await
    .expect("gzipped single-file binary should ingest from MemCache");
    assert_eq!(std::fs::read(&gz_paths["bin/tool"].path).unwrap(), b"gzipped-bin");

    // Tarball binary served from MemCache without hitting the network.
    let mut tar_buf = Vec::new();
    {
        let encoder = flate2::write::GzEncoder::new(&mut tar_buf, flate2::Compression::default());
        let mut tar = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        let data = b"tarball-bin";
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, "tool-v1.0.0/bin/tool", data.as_slice()).unwrap();
        tar.into_inner()
            .unwrap()
            .finish()
            .unwrap();
    }
    let tar_integrity = ssri::IntegrityOpts::new()
        .algorithm(ssri::Algorithm::Sha256)
        .chain(&tar_buf)
        .result();
    let tar_url = "https://example.invalid/tool.tar.gz";
    mem_cache.insert_binary_download(tar_url, &tar_integrity, tar_buf);
    let tar_binary = BinaryResolution {
        archive: BinaryArchive::Tarball,
        url: tar_url.to_string(),
        integrity: tar_integrity,
        bin: BinarySpec::Single("bin/tool".to_string()),
        prefix: None,
    };
    let tar_paths = crate::install_package_by_snapshot::runtime::fetch_binary_resolution_to_cas::<
        pnpm_reporter::SilentReporter,
    >(&tar_binary, &download, &package_key, None, Some(&mem_cache))
    .await
    .expect("tarball binary should ingest from MemCache");
    assert!(tar_paths.contains_key("bin/tool"));
    assert!(tar_paths.contains_key("package.json"));

    // Tampered cached bytes must fail integrity verification.
    let bad_url = "https://example.invalid/tampered";
    mem_cache.insert_binary_download(bad_url, &file_integrity, b"tampered".to_vec());
    let bad_binary = BinaryResolution {
        archive: BinaryArchive::File,
        url: bad_url.to_string(),
        integrity: file_integrity,
        bin: BinarySpec::Single("bin/tool".to_string()),
        prefix: None,
    };
    let err = crate::install_package_by_snapshot::runtime::fetch_binary_resolution_to_cas::<
        pnpm_reporter::SilentReporter,
    >(&bad_binary, &download, &package_key, None, Some(&mem_cache))
    .await
    .expect_err("tampered cached bytes must fail integrity verification");
    assert!(matches!(err, crate::InstallPackageBySnapshotError::DownloadTarball(_)));

    drop(download);
    drop(writer);
    writer_task.await.unwrap().unwrap();
}

fn offline_binary_download<'a>(
    config: &'a pnpm_config::Config,
    http_client: &'a pnpm_network::ThrottledClient,
    index: Option<pnpm_store_dir::SharedReadonlyStoreIndex>,
    writer: &std::sync::Arc<pnpm_store_dir::StoreIndexWriter>,
) -> pnpm_tarball::IngestTarballToStore<'a> {
    pnpm_tarball::IngestTarballToStore {
        fetching: pnpm_tarball::ArchiveFetchOptions {
            http_client,
            retry_opts: config.retry_opts(),
            offline: true,
            tar_limits: pnpm_tarball::TarLimits::default(),
            auth_headers: &config.auth_headers,
        },
        package: pnpm_tarball::TarballPackage {
            integrity_kind: pnpm_tarball::IntegrityKind::Resource,
            integrity: None,
            unpacked_size: None,
            file_count: None,
            url: "",
            id: "tool@aqua:acme/tool@1.0.0",
        },
        store: pnpm_tarball::ArchiveStoreContext {
            dir: std::borrow::Cow::Borrowed(&config.store_dir),
            index,
            index_writer: Some(std::sync::Arc::clone(writer)),
            prefetched_cas_paths: None,
            verify_integrity: true,
            strict_pkg_content_check: false,
            verified_files_cache: pnpm_store_dir::SharedVerifiedFilesCache::default(),
        },
        requester: "/project",
        ignore_file_pattern: None,
        progress_reported: None,
        store_projection: pnpm_tarball::ArchiveStoreProjection::RawArchive,
    }
}

/// An earlier pnpm wrote the row of every layout under a key without the
/// layout. A bare program's row is told from the row of the same bytes
/// unpacked as an archive by its program, which is the download itself.
#[tokio::test]
async fn a_row_under_a_key_without_a_layout_is_adopted_only_for_the_layout_that_wrote_it() {
    use crate::install_package_by_snapshot::runtime::{
        binary_store_index_key,
        fetch_binary_resolution_to_cas,
    };
    use pnpm_store_dir::{
        StoreIndex,
        StoreIndexWriter,
    };

    let store_tmp = tempfile::tempdir().unwrap();
    let config = leaked_offline_config("https://registry.test", store_tmp.path());
    let http_client = pnpm_network::ThrottledClient::default();
    let package_key: PackageKey = "tool@aqua:acme/tool@1.0.0".parse().unwrap();
    let bytes = b"#!/bin/sh\necho ok\n".to_vec();
    let binary = BinaryResolution {
        archive: BinaryArchive::File,
        url: "https://example.invalid/tool".to_string(),
        integrity: ssri::IntegrityOpts::new()
            .algorithm(ssri::Algorithm::Sha256)
            .chain(&bytes)
            .result(),
        bin: BinarySpec::Single("tool".to_string()),
        prefix: None,
    };

    let (writer, writer_task) = StoreIndexWriter::spawn(&config.store_dir);
    let mem_cache = pnpm_tarball::MemCache::new();
    mem_cache.insert_binary_download(&binary.url, &binary.integrity, bytes);
    let download = offline_binary_download(config, &http_client, None, &writer);
    fetch_binary_resolution_to_cas::<pnpm_reporter::SilentReporter>(
        &binary,
        &download,
        &package_key,
        None,
        Some(&mem_cache),
    )
    .await
    .expect("the program is stored from the downloaded bytes");
    drop((download, writer));
    writer_task.await.unwrap().unwrap();

    let key = binary_store_index_key(&package_key, &binary).unwrap();
    let manifest = synthesize_runtime_manifest_bytes(&package_key, &binary).unwrap();
    let key_without_layout = pnpm_tarball::store_index_key_without_layout(
        &manifest,
        &binary.integrity.to_string(),
        &package_key.pkg_id(),
    );
    assert_ne!(key, key_without_layout);

    let mut index = StoreIndex::open_in(&config.store_dir).unwrap();
    let read_row = |index: &StoreIndex| {
        index
            .get(&key)
            .unwrap()
            .expect("the row of the program")
    };
    let (the_download, mut unpacked) = (read_row(&index), read_row(&index));
    let other = config.store_dir.write_cas_file(b"unpacked", true).unwrap();
    unpacked.files.insert("tool".into(), other.index_entry(0o755, None));
    index
        .delete_many(std::slice::from_ref(&key))
        .unwrap();
    drop(index);

    for (earlier, is_adopted) in [(unpacked, false), (the_download, true)] {
        let index = StoreIndex::open_in(&config.store_dir).unwrap();
        index.set(&key_without_layout, &earlier).unwrap();
        drop(index);
        let (writer, writer_task) = StoreIndexWriter::spawn(&config.store_dir);
        let index = StoreIndex::shared_readonly_in(&config.store_dir);
        let download = offline_binary_download(config, &http_client, index, &writer);
        let fetched = fetch_binary_resolution_to_cas::<pnpm_reporter::SilentReporter>(
            &binary,
            &download,
            &package_key,
            None,
            None,
        )
        .await;
        drop((download, writer));
        writer_task.await.unwrap().unwrap();
        assert_eq!(fetched.is_ok(), is_adopted, "{:?}", fetched.err());
        let index = StoreIndex::open_in(&config.store_dir).unwrap();
        assert_eq!(index.get(&key).unwrap().is_some(), is_adopted);
    }

    // The bare-program row is still under the key without a layout, which an
    // earlier pnpm also read for the same download locked as an archive.
    let as_tarball = BinaryResolution { archive: BinaryArchive::Tarball, ..binary.clone() };
    let (writer, writer_task) = StoreIndexWriter::spawn(&config.store_dir);
    let index = StoreIndex::shared_readonly_in(&config.store_dir);
    let download = offline_binary_download(config, &http_client, index, &writer);
    let fetched = fetch_binary_resolution_to_cas::<pnpm_reporter::SilentReporter>(
        &as_tarball,
        &download,
        &package_key,
        None,
        None,
    )
    .await;
    drop((download, writer));
    writer_task.await.unwrap().unwrap();
    assert!(fetched.is_err(), "the bare program is not served as the unpacked archive");
}
