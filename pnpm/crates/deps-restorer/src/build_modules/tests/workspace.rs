#[cfg(unix)]
use super::{
    super::BuildModules,
    TEST_LOGGED_METHODS,
    create_marker_pkg,
    policy_from_specs,
    root_importers,
};
use super::{
    super::{
        RebuildOptions,
        build_requirements::{
            RequiresBuildInputs,
            requires_build_by_key,
        },
        slots::PkgRoots,
    },
    key,
};
use crate::{
    SkippedSnapshots,
    VirtualStoreLayout,
};
#[cfg(unix)]
use pnpm_config::PackageImportMethod;
use pnpm_lockfile::SnapshotEntry;
#[cfg(unix)]
use pnpm_reporter::SilentReporter;
use std::collections::HashMap;
use tempfile::tempdir;

/// A `pnpm rebuild <pkg>` with a selection runs scripts ONLY for the
/// selected package, even with the side-effects cache disabled (so its
/// `is_built` short-circuit cannot fire). Both packages are allowed to
/// build, so without the rebuild-selection gate `zzz` would also run.
#[cfg(unix)]
#[test]
fn rebuild_selection_runs_only_selected_scripts() {
    let snapshots = HashMap::from([
        (key("aaa", "1.0.0"), SnapshotEntry::default()),
        (key("zzz", "1.0.0"), SnapshotEntry::default()),
    ]);
    let importers = root_importers(&[("aaa", "1.0.0"), ("zzz", "1.0.0")]);
    let policy = policy_from_specs([("aaa", true), ("zzz", true)], false);

    let virtual_store_dir = tempdir().expect("create temp dir");
    let modules_dir = tempdir().expect("create temp dir");
    let lockfile_dir = tempdir().expect("create temp dir");

    let aaa_dir = create_marker_pkg(virtual_store_dir.path(), &key("aaa", "1.0.0"));
    let zzz_dir = create_marker_pkg(virtual_store_dir.path(), &key("zzz", "1.0.0"));

    let rebuild = RebuildOptions {
        selected_snapshots: None,
        selected_names: Some(std::iter::once("aaa".to_string()).collect()),
        pending_projects: Vec::new(),
        check_lockfile_patches_only: false,
        skip_if_has_side_effects_cache: false,
    };

    BuildModules {
        cache: crate::BuildCacheContext {
            captured: None,
            side_effects: crate::CachedSideEffects { overlays: None, rows: None },
            engine_name: None,
            read: false,
            write: false,
            publisher: None,
            store: None,
            frozen_store: false,
        },
        directories: crate::BuildLayout {
            link_options: &pnpm_cmd_shim::LinkBinsOptions::default(),
            layout: &VirtualStoreLayout::legacy(
                virtual_store_dir.path(),
                usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
            ),
            pkg_roots_by_key: None,
            gather_ancestor_bin_paths: false,
            modules_dir: modules_dir.path(),
            lockfile_dir: lockfile_dir.path(),
            import_method: PackageImportMethod::Auto,
            logged_methods: &TEST_LOGGED_METHODS,
        },
        graph: crate::BuildGraphInputs {
            snapshots: Some(&snapshots),
            packages: None,
            patches: None,
            requires_build_by_snapshot: None,
            importers: &importers,
            dependency_groups: None,
            build_scope: None,
            kept_copies: crate::KeptCopies::None,
            variations_platform: None,
        },
        scripts: crate::BuildScriptOptions {
            extra_env: &HashMap::new(),
            user_agent: "pnpm/test",
            path: crate::ScriptPath { extra_bin_paths: &[], private_hoisting: false },
            shell: None,
            shell_emulator: false,
            unsafe_perm: true,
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

        rebuild: Some(&rebuild),
    }
    .run::<SilentReporter>()
    .expect("rebuild runs");

    assert!(aaa_dir.join("built-marker").exists(), "the selected package's script ran");
    assert!(
        !zzz_dir.join("built-marker").exists(),
        "the non-selected package's script must not run",
    );
}

/// A rebuild selection answers for the packages outside it without
/// inspecting them. `zzz` ships a postinstall script, so an inspection would
/// mark it as requiring a build.
#[cfg(unix)]
#[test]
fn rebuild_selection_leaves_the_other_packages_uninspected() {
    let aaa = key("aaa", "1.0.0");
    let zzz = key("zzz", "1.0.0");
    let snapshots = HashMap::from([
        (aaa.clone(), SnapshotEntry::default()),
        (zzz.clone(), SnapshotEntry::default()),
    ]);
    let virtual_store_dir = tempdir().expect("create temp dir");
    create_marker_pkg(virtual_store_dir.path(), &aaa);
    create_marker_pkg(virtual_store_dir.path(), &zzz);
    let layout = VirtualStoreLayout::legacy(
        virtual_store_dir.path(),
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let rebuild = RebuildOptions {
        selected_names: Some(std::iter::once("aaa".to_string()).collect()),
        ..Default::default()
    };

    let requires_build = requires_build_by_key(RequiresBuildInputs {
        snapshots: &snapshots,
        skipped: &SkippedSnapshots::default(),
        pkg_roots: PkgRoots { layout: &layout, by_key: None },
        prefetched: None,
        patches: None,
        rebuild: Some(&rebuild),
    });

    assert_eq!(requires_build.get(&aaa), Some(&true));
    assert_eq!(requires_build.get(&zzz), Some(&false));
}

/// A rebuild of edited files reads every installed copy of the selected
/// snapshot, since the user may have edited any one of them. Only the second
/// copy here declares a build script.
#[test]
fn edited_rebuild_reads_every_copy_of_the_snapshot() {
    let edited = key("edited", "1.0.0");
    let snapshots = HashMap::from([(edited.clone(), SnapshotEntry::default())]);
    let root = tempdir().expect("create temp dir");
    let first = root.path().join("node_modules/edited");
    let second = root.path().join("node_modules/parent/node_modules/edited");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(first.join("package.json"), r#"{"name":"edited","version":"1.0.0"}"#).unwrap();
    std::fs::write(
        second.join("package.json"),
        r#"{"name":"edited","version":"1.0.0","scripts":{"postinstall":"true"}}"#,
    )
    .unwrap();
    let by_key = HashMap::from([(edited.clone(), vec![first, second])]);
    let layout = VirtualStoreLayout::legacy(
        root.path(),
        usize::try_from(pnpm_config::default_virtual_store_dir_max_length()).unwrap(),
    );
    let prefetched = HashMap::from([(edited.clone(), false)]);
    let rebuild = RebuildOptions {
        selected_snapshots: Some(std::iter::once(edited.clone()).collect()),
        ..Default::default()
    };

    let requires_build = requires_build_by_key(RequiresBuildInputs {
        snapshots: &snapshots,
        skipped: &SkippedSnapshots::default(),
        pkg_roots: PkgRoots { layout: &layout, by_key: Some(&by_key) },
        prefetched: Some(&prefetched),
        patches: None,
        rebuild: Some(&rebuild),
    });

    assert_eq!(requires_build.get(&edited), Some(&true));
}
