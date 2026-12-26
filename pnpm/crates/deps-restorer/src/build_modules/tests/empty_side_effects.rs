use super::{
    super::{
        BuildModules,
        RebuildOptions,
        slots::virtual_store_dir_for_key,
    },
    TEST_LOGGED_METHODS,
    create_failing_postinstall_fixture,
    gvs_layout,
    key,
    policy_from_specs,
    root_importers,
};
use crate::{
    SideEffectsMapsBySnapshot,
    SkippedSnapshots,
    VirtualStoreLayout,
};
use pnpm_config::PackageImportMethod;
use pnpm_lockfile::{
    PackageKey,
    PackageMetadata,
    SnapshotEntry,
};
use pnpm_reporter::SilentReporter;
use std::{
    collections::HashMap,
    sync::Arc,
};
use tempfile::tempdir;

const ENGINE: &str = "darwin;arm64;node20";

pub(super) fn registry_package() -> PackageMetadata {
    PackageMetadata {
        specifiers: None,
        resolution: pnpm_lockfile::LockfileResolution::Registry(pnpm_lockfile::RegistryResolution {
            integrity: "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                .parse()
                .expect("parse integrity"),
            revision: None,
        }),
        version: None,
        engines: None,
        cpu: None,
        os: None,
        libc: None,
        deprecated: None,
        has_bin: None,
        prepare: None,
        bundled_dependencies: None,
        peer_dependencies: None,
        peer_dependencies_meta: None,
    }
}

/// Runs the build of `@pnpm.e2e/failing-postinstall`, whose script exits
/// with 1, while the side-effects cache holds an empty row for it: a build
/// that ran before and changed nothing inside the package. The overlay
/// comes from the store's read path. The script running is observable as
/// an error. With `global_virtual_store`, the package is placed in its slot.
fn build_with_an_empty_row(
    rebuild: Option<&RebuildOptions>,
    global_virtual_store: bool,
) -> Result<(), String> {
    let pkg_key = key("@pnpm.e2e/failing-postinstall", "1.0.0");
    let snapshots = HashMap::from([(pkg_key.clone(), SnapshotEntry::default())]);
    let packages: HashMap<PackageKey, PackageMetadata> =
        HashMap::from([(pkg_key.without_peer(), registry_package())]);
    let importers = root_importers(&[("@pnpm.e2e/failing-postinstall", "1.0.0")]);
    let policy = policy_from_specs([], true);

    let virtual_store_dir = tempdir().expect("create temp dir");
    let modules_dir = tempdir().expect("create temp dir");
    let lockfile_dir = tempdir().expect("create temp dir");
    let store = tempdir().expect("create temp dir");
    let legacy_layout = VirtualStoreLayout::legacy(
        virtual_store_dir.path(),
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let layout =
        if global_virtual_store { gvs_layout(virtual_store_dir.path()) } else { &legacy_layout };
    let pkg_dir = create_failing_postinstall_fixture(virtual_store_dir.path(), &pkg_key);
    if global_virtual_store {
        let slot = virtual_store_dir_for_key(layout, &pkg_key);
        std::fs::create_dir_all(&slot).expect("create the slot");
        std::fs::copy(pkg_dir.join("package.json"), slot.join("package.json"))
            .expect("place the package");
    }
    let stored_manifest = store.path().join("package.json");
    std::fs::copy(pkg_dir.join("package.json"), &stored_manifest).expect("store the manifest");
    let base_files =
        pnpm_fs::CasPaths::from([("package.json".to_string(), stored_manifest.into())]);

    let dep_graph = crate::build_deps_graph(&snapshots, &packages);
    let cache_key = pnpm_graph_hasher::calc_dep_state(
        &dep_graph,
        &mut pnpm_graph_hasher::DepsStateCache::new(),
        &pkg_key,
        &pnpm_graph_hasher::CalcDepStateOptions {
            engine_name: ENGINE,
            patch_file_hash: None,
            include_dep_graph_hash: true,
            env_hash: None,
        },
    );
    let overlay = pnpm_store_dir::side_effects_overlay(
        &pnpm_store_dir::StoreDir::new(store.path()),
        &cache_key,
        &pnpm_store_dir::SideEffectsDiff { added: None, deleted: None, remote_origin: None },
        &base_files,
    )
    .expect("an empty row is a cache hit");
    let overlays: SideEffectsMapsBySnapshot =
        HashMap::from([(pkg_key, Arc::new(HashMap::from([(cache_key, overlay)])))]);

    BuildModules {
        cache: crate::BuildCacheContext {
            captured: None,
            side_effects: crate::CachedSideEffects { overlays: Some(&overlays) },
            engine_name: Some(ENGINE),
            read: true,
            write: false,
            publisher: None,
            store: None,
            frozen_store: false,
        },
        directories: crate::BuildLayout {
            link_options: &pnpm_cmd_shim::LinkBinsOptions::default(),
            layout,
            pkg_roots_by_key: None,
            gather_ancestor_bin_paths: false,
            modules_dir: modules_dir.path(),
            lockfile_dir: lockfile_dir.path(),
            import_method: PackageImportMethod::Auto,
            logged_methods: &TEST_LOGGED_METHODS,
        },
        graph: crate::BuildGraphInputs {
            snapshots: Some(&snapshots),
            packages: Some(&packages),
            patches: None,
            requires_build_by_snapshot: None,
            importers: &importers,
            dependency_groups: None,
            build_scope: crate::BuildScope::default(),
            variations_platform: None,
        },
        scripts: crate::BuildScriptOptions {
            extra_env: &HashMap::new(),
            user_agent: "pnpm/test",
            path: crate::ScriptPath { extra_bin_paths: &[], private_hoisting: false },
            shell: None,
            shell_emulator: false,
            ignore: false,
            patched_engines: crate::PatchedEngineCheck {
                engine_strict: false,
                node_version: None,
                install_state_dir: None,
            },
        },
        allow_build_policy: &policy,
        child_concurrency: 1,
        skipped: &SkippedSnapshots::default(),
        rebuild,
    }
    .run::<SilentReporter>()
    .map(drop)
    .map_err(|error| error.to_string())
}

fn rebuild_options(skip_if_has_side_effects_cache: bool) -> RebuildOptions {
    RebuildOptions {
        selected_snapshots: None,
        selected_names: None,
        pending_projects: Vec::new(),
        check_lockfile_patches_only: true,
        skip_if_has_side_effects_cache,
    }
}

/// The build ran before and changed nothing in its package, so a rebuild
/// that skips cached builds does not run it again.
#[test]
fn rebuild_skipping_cached_builds_skips_a_build_with_an_empty_row() {
    for global_virtual_store in [false, true] {
        build_with_an_empty_row(Some(&rebuild_options(true)), global_virtual_store)
            .unwrap_or_else(|error| panic!("gvs={global_virtual_store}: {error}"));
    }
}

#[test]
fn plain_rebuild_runs_a_build_with_an_empty_row() {
    for global_virtual_store in [false, true] {
        build_with_an_empty_row(Some(&rebuild_options(false)), global_virtual_store)
            .expect_err("a plain rebuild runs every selected script");
    }
}

/// An install takes an empty row as a cache hit, as it does a row with
/// files. A build whose effect lies outside its package is opted out with
/// `sideEffectsCache.exclude`.
#[test]
fn install_skips_a_build_with_an_empty_row() {
    for global_virtual_store in [false, true] {
        build_with_an_empty_row(None, global_virtual_store)
            .unwrap_or_else(|error| panic!("gvs={global_virtual_store}: {error}"));
    }
}
