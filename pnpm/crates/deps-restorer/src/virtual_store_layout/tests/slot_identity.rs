use super::{
    super::{
        VirtualStoreLayout,
        global_virtual_store_version_dir,
    },
    alias,
    cyclic_slot_suffixes,
    make_config,
    package_metadata,
    registry_metadata,
    snapshot_with_link,
};
use pnpm_lockfile::{
    DirectoryResolution,
    LockfileEntries,
    LockfileResolution,
    PackageKey,
    PackageMetadata,
    PkgName,
    RegistryResolution,
    SnapshotDepRef,
    SnapshotEntry,
    TarballResolution,
};
use pretty_assertions::{
    assert_eq,
    assert_ne,
};
use std::{
    collections::{
        HashMap,
        HashSet,
    },
    path::{
        Path,
        PathBuf,
    },
};

#[test]
fn slot_dir_uses_flat_name_when_gvs_off() {
    let config = make_config(
        false,
        PathBuf::from("/tmp/proj/node_modules/.pnpm"),
        PathBuf::from("/tmp/store/links"),
    );
    let layout = VirtualStoreLayout::new(&config, Some("ignored"), None, None, None, None);
    let key: PackageKey = "@scope/foo@1.2.3".parse().unwrap();
    assert_eq!(
        layout.slot_dir(&key),
        PathBuf::from("/tmp/proj/node_modules/.pnpm/@scope+foo@1.2.3"),
    );
}
#[test]
fn slot_dir_uses_gvs_layout_when_gvs_on() {
    let config = make_config(
        true,
        PathBuf::from("/tmp/proj/node_modules/.pnpm"),
        PathBuf::from("/tmp/store/links"),
    );
    let key: PackageKey = "@scope/foo@1.2.3".parse().unwrap();
    let mut packages = HashMap::new();
    packages.insert(
        key.clone(),
        PackageMetadata {
            specifiers: None,
            resolution: LockfileResolution::Registry(RegistryResolution {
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
        },
    );
    let mut snapshots = HashMap::new();
    snapshots.insert(key.clone(), SnapshotEntry::default());
    let layout = VirtualStoreLayout::new(
        &config,
        Some("darwin-arm64-node20"),
        Some(&snapshots),
        Some(&packages),
        None,
        None,
    );
    let slot = layout.slot_dir(&key);
    let stripped = slot
        .strip_prefix("/tmp/store/links/@scope/foo/1.2.3/")
        .expect("slot dir must live under <root>/<scope>/<name>/<version>/ when GVS is on");
    assert_eq!(
        stripped.to_string_lossy().len(),
        64,
        "trailing hash component must be a full sha256 hex digest",
    );
}
/// Unscoped packages get an `@/` prefix so every entry in the
/// shared store sits at the same `<scope>/<name>/<version>/<hash>`
/// depth, easier `readdir`-driven traversal.
#[test]
fn slot_dir_prefixes_unscoped_with_at_slash_under_gvs() {
    let config = make_config(
        true,
        PathBuf::from("/tmp/proj/node_modules/.pnpm"),
        PathBuf::from("/tmp/store/links"),
    );
    let key: PackageKey = "foo@1.0.0".parse().unwrap();
    let mut packages = HashMap::new();
    packages.insert(
        key.clone(),
        PackageMetadata {
            specifiers: None,
            resolution: LockfileResolution::Registry(RegistryResolution {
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
        },
    );
    let mut snapshots = HashMap::new();
    snapshots.insert(key.clone(), SnapshotEntry::default());
    let layout = VirtualStoreLayout::new(
        &config,
        Some("linux-x64-node22"),
        Some(&snapshots),
        Some(&packages),
        None,
        None,
    );
    let slot = layout.slot_dir(&key);
    let _ = slot
        .strip_prefix("/tmp/store/links/@/foo/1.0.0/")
        .expect("unscoped GVS slots live under <root>/@/<name>/<version>/<hash>");
}
#[test]
fn gvs_version_dir_requires_exact_name_and_version_components() {
    let root = PathBuf::from("store").join("links");
    let scoped: PackageKey = "@scope/foo@1.2.3".parse().expect("parse scoped key");
    let unscoped: PackageKey = "foo@1.2.3".parse().expect("parse unscoped key");
    assert_eq!(
        global_virtual_store_version_dir(&root, &scoped, None),
        Some(
            root.join("@scope")
                .join("foo")
                .join("1.2.3")
        ),
    );
    assert_eq!(
        global_virtual_store_version_dir(&root, &unscoped, None),
        Some(root.join("@").join("foo").join("1.2.3")),
    );

    for key in ["../other@1.2.3", "@scope/../other@1.2.3", r"@scope\evil/foo@1.2.3"] {
        let key: PackageKey = key.parse().expect("parse unsafe package name");
        assert_eq!(global_virtual_store_version_dir(&root, &key, None), None);
    }

    let registry = RegistryResolution {
        integrity: "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
            .parse()
            .expect("parse integrity"),
        revision: None,
    };
    for version in ["../@/other/1.2.3", r"..\@\other\1.2.3"] {
        let metadata =
            package_metadata(LockfileResolution::Registry(registry.clone()), Some(version));
        assert_eq!(global_virtual_store_version_dir(&root, &unscoped, Some(&metadata)), None);
    }
}
#[test]
fn slot_dir_engine_specific_when_snapshot_is_built() {
    let config = make_config(
        true,
        PathBuf::from("/tmp/proj/node_modules/.pnpm"),
        PathBuf::from("/tmp/store/links"),
    );
    let key: PackageKey = "native-pkg@1.0.0".parse().unwrap();
    let mut packages = HashMap::new();
    packages.insert(
        key.clone(),
        PackageMetadata {
            specifiers: None,
            resolution: LockfileResolution::Registry(RegistryResolution {
                integrity: "sha512-CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC"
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
        },
    );
    let mut snapshots = HashMap::new();
    snapshots.insert(key.clone(), SnapshotEntry::default());
    let allowed: std::collections::HashSet<String> =
        std::iter::once("native-pkg".to_string()).collect();
    let policy = crate::AllowBuildPolicy::new(allowed, std::collections::HashSet::new(), false);
    let darwin = VirtualStoreLayout::new(
        &config,
        Some("darwin-arm64-node20"),
        Some(&snapshots),
        Some(&packages),
        Some(&policy),
        None,
    )
    .slot_dir(&key);
    let linux = VirtualStoreLayout::new(
        &config,
        Some("linux-x64-node22"),
        Some(&snapshots),
        Some(&packages),
        Some(&policy),
        None,
    )
    .slot_dir(&key);
    assert_ne!(darwin, linux, "builder snapshot must partition GVS slot by engine string");
}
#[test]
fn missing_metadata_keeps_source_dep_path_untrusted_for_gvs() {
    let config = make_config(
        true,
        PathBuf::from("/tmp/proj/node_modules/.pnpm"),
        PathBuf::from("/tmp/store/links"),
    );
    let key: PackageKey = "spoofed@git-hosted#abc123".parse().unwrap();
    let mut snapshots = HashMap::new();
    snapshots.insert(key.clone(), SnapshotEntry::default());
    let packages = HashMap::new();
    let allowed: HashSet<String> = std::iter::once("spoofed".to_string()).collect();
    let policy = crate::AllowBuildPolicy::new(allowed, HashSet::new(), false);
    let darwin = VirtualStoreLayout::new(
        &config,
        Some("darwin-arm64-node20"),
        Some(&snapshots),
        Some(&packages),
        Some(&policy),
        None,
    )
    .slot_dir(&key);
    let linux = VirtualStoreLayout::new(
        &config,
        Some("linux-x64-node22"),
        Some(&snapshots),
        Some(&packages),
        Some(&policy),
        None,
    )
    .slot_dir(&key);
    assert_eq!(darwin, linux, "source depPath with missing metadata must not be name-allowed");
}
/// Per-snapshot `engines.runtime` resolution: two builder
/// siblings that pin *different* Node majors must land on
/// different GVS slots even when given the same install-wide
/// fallback engine. The bin linker spawns each pinning package's
/// lifecycle scripts through its own downloaded Node, so anchoring
/// the engine portion of the hash to a single install-wide value
/// would produce the wrong side-effects-cache key for cross-pinning
/// installs.
#[test]
fn cross_pinning_siblings_get_distinct_slots() {
    let config = make_config(
        true,
        PathBuf::from("/tmp/proj/node_modules/.pnpm"),
        PathBuf::from("/tmp/store/links"),
    );

    let pins_22: PackageKey = "pins-22@1.0.0".parse().unwrap();
    let pins_20: PackageKey = "pins-20@1.0.0".parse().unwrap();
    let node22_key: PackageKey = "node@runtime:22.11.0".parse().unwrap();
    let node20_key: PackageKey = "node@runtime:20.18.0".parse().unwrap();

    let mut packages = HashMap::new();
    let integrities = [
        (
            pins_22.clone(),
            "sha512-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ),
        (
            pins_20.clone(),
            "sha512-BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        ),
        (
            node22_key.clone(),
            "sha512-CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC",
        ),
        (
            node20_key.clone(),
            "sha512-DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD",
        ),
    ];
    for (key, integrity_str) in integrities {
        packages.insert(
            key,
            PackageMetadata {
                specifiers: None,
                resolution: LockfileResolution::Registry(RegistryResolution {
                    integrity: integrity_str.parse().expect("parse integrity"),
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
            },
        );
    }

    // Two builder siblings, each with `dependencies.node:
    // runtime:<major>`, the desugared form the resolver writes
    // for a manifest-level `engines.runtime` declaration.
    let mut pins_22_deps = HashMap::new();
    pins_22_deps.insert(
        PkgName::parse("node").expect("parse pkg name"),
        SnapshotDepRef::Plain("runtime:22.11.0".parse().expect("parse ver-peer")),
    );
    let pins_22_snapshot =
        SnapshotEntry { dependencies: Some(pins_22_deps), ..SnapshotEntry::default() };

    let mut pins_20_deps = HashMap::new();
    pins_20_deps.insert(
        PkgName::parse("node").expect("parse pkg name"),
        SnapshotDepRef::Plain("runtime:20.18.0".parse().expect("parse ver-peer")),
    );
    let pins_20_snapshot =
        SnapshotEntry { dependencies: Some(pins_20_deps), ..SnapshotEntry::default() };

    let mut snapshots = HashMap::new();
    snapshots.insert(pins_22.clone(), pins_22_snapshot);
    snapshots.insert(pins_20.clone(), pins_20_snapshot);
    snapshots.insert(node22_key, SnapshotEntry::default());
    snapshots.insert(node20_key, SnapshotEntry::default());

    // Both siblings are approved builders so the engine portion
    // of the hash isn't dropped by the engine-agnostic gating.
    let allowed: std::collections::HashSet<String> =
        ["pins-22".to_string(), "pins-20".to_string()].into_iter().collect();
    let policy = crate::AllowBuildPolicy::new(allowed, std::collections::HashSet::new(), false);

    // Same install-wide fallback for both layout queries, the
    // divergence has to come from the per-snapshot pin lookup.
    let layout = VirtualStoreLayout::new(
        &config,
        Some("darwin;arm64;node24"),
        Some(&snapshots),
        Some(&packages),
        Some(&policy),
        None,
    );
    let slot_22 = layout.slot_dir(&pins_22);
    let slot_20 = layout.slot_dir(&pins_20);
    assert_ne!(slot_22, slot_20, "cross-pinning builders must land on distinct GVS slots");
}
#[test]
fn gvs_version_segment_anchors_directory_deps() {
    let semver: PackageKey = "foo@1.2.3".parse().unwrap();
    assert_eq!(super::super::gvs_version_segment(None, &semver.suffix), "1.2.3");

    // The lockfile records no version for a directory snapshot, and the
    // install path that resolves from manifests does know it, so the
    // segment has to be the same either way, or a re-install would
    // relocate the package.
    let dir_dep: PackageKey = "b@file:packages/b".parse().unwrap();
    let dir_metadata = package_metadata(
        LockfileResolution::Directory(DirectoryResolution { directory: "packages/b".to_string() }),
        None,
    );
    assert_eq!(
        super::super::gvs_version_segment(Some(&dir_metadata), &dir_dep.suffix),
        "directory",
    );

    // A local tarball is content-addressed and does carry a version.
    let tarball_dep: PackageKey = "tar-dep@file:vendor/dep.tgz".parse().unwrap();
    let tarball_metadata = package_metadata(
        LockfileResolution::Tarball(TarballResolution {
            tarball: "file:vendor/dep.tgz".to_string(),
            integrity: None,
            revision: None,
            git_hosted: None,
            path: None,
        }),
        Some("0.0.0"),
    );
    assert_eq!(
        super::super::gvs_version_segment(Some(&tarball_metadata), &tarball_dep.suffix),
        "0.0.0",
    );
}
#[test]
fn gvs_version_segment_strips_the_registry_name() {
    let named: PackageKey = "is-number@npmjs:7.0.0".parse().unwrap();
    assert_eq!(super::super::gvs_version_segment(None, &named.suffix), "7.0.0");

    let scoped: PackageKey = "@acme/sdk@gh:1.2.3".parse().unwrap();
    assert_eq!(super::super::gvs_version_segment(None, &scoped.suffix), "1.2.3");
}
#[test]
fn named_registry_slots_share_the_version_dir_but_not_the_hash() {
    let root = PathBuf::from("/tmp/store/links");
    let config = make_config(true, PathBuf::from("/tmp/proj/node_modules/.pnpm"), root.clone());
    let work: PackageKey = "is-number@work:7.0.0".parse().unwrap();
    let gh: PackageKey = "is-number@gh:7.0.0".parse().unwrap();
    let mut packages = HashMap::new();
    packages.insert(work.clone(), registry_metadata("A"));
    packages.insert(gh.clone(), registry_metadata("A"));
    let snapshots: HashMap<_, _> =
        [(work.clone(), SnapshotEntry::default()), (gh.clone(), SnapshotEntry::default())].into();
    let layout = VirtualStoreLayout::new(
        &config,
        Some("linux-x64-node22"),
        Some(&snapshots),
        Some(&packages),
        None,
        None,
    );

    let version_dir = root
        .join("@")
        .join("is-number")
        .join("7.0.0");
    assert_eq!(global_virtual_store_version_dir(&root, &work, None), Some(version_dir.clone()));
    let work_slot = layout.slot_dir(&work);
    let gh_slot = layout.slot_dir(&gh);
    assert_eq!(work_slot.parent(), Some(version_dir.as_path()));
    assert_eq!(gh_slot.parent(), Some(version_dir.as_path()));
    assert_ne!(work_slot, gh_slot, "the registry name must still reach the slot hash");
}
/// A `link:` dependency is materialized as a symlink out of the store,
/// so the slot holding it belongs to whichever directory the lockfile's
/// relative target resolves to. Two projects linking *different*
/// directories must not land on one slot, the peer suffix that tells
/// their dep paths apart is deliberately absent from the GVS hash, so
/// without the link scope they would collide and share whichever
/// symlink was written first.
#[test]
fn snapshots_with_link_deps_get_a_slot_per_link_target() {
    let key: PackageKey = "react-dom@18.3.1(react@fake-react)".parse().unwrap();
    let mut packages = HashMap::new();
    packages.insert(
        key.without_peer(),
        package_metadata(
            LockfileResolution::Tarball(TarballResolution {
                tarball: "https://registry.npmjs.org/react-dom/-/react-dom-18.3.1.tgz".to_string(),
                integrity: None,
                revision: None,
                git_hosted: None,
                path: None,
            }),
            Some("18.3.1"),
        ),
    );
    let config = make_config(
        true,
        PathBuf::from("/tmp/proj/node_modules/.pnpm"),
        PathBuf::from("/tmp/store/links"),
    );
    let slot_for = |target: &str| {
        let mut snapshots = HashMap::new();
        snapshots.insert(key.clone(), snapshot_with_link("react", target));
        VirtualStoreLayout::new(
            &config,
            None,
            Some(&snapshots),
            Some(&packages),
            None,
            Some(Path::new("/home/user/proj")),
        )
        .slot_dir(&key)
    };

    assert_ne!(slot_for("../react-a"), slot_for("../react-b"));
}
/// A linked target affects every package whose dependency graph reaches
/// it, not just the snapshot that declares the `link:` edge. Otherwise
/// an ancestor slot can be reused with a child slot from another project.
#[test]
fn link_targets_propagate_through_transitive_ancestor_slots() {
    let parent_key: PackageKey = "wrapper@1.0.0".parse().unwrap();
    let child_key: PackageKey = "react-dom@18.3.1(react@fake-react)".parse().unwrap();
    let packages = HashMap::from([
        (parent_key.without_peer(), registry_metadata("PARENT")),
        (child_key.without_peer(), registry_metadata("CHILD")),
    ]);
    let config = make_config(
        true,
        PathBuf::from("/tmp/proj/node_modules/.pnpm"),
        PathBuf::from("/tmp/store/links"),
    );
    let slots_for = |target: &str| {
        let parent = SnapshotEntry {
            dependencies: Some(HashMap::from([(
                alias("react-dom"),
                SnapshotDepRef::Alias(child_key.clone()),
            )])),
            ..SnapshotEntry::default()
        };
        let snapshots = HashMap::from([
            (parent_key.clone(), parent),
            (child_key.clone(), snapshot_with_link("react", target)),
        ]);
        let layout = VirtualStoreLayout::new(
            &config,
            None,
            Some(&snapshots),
            Some(&packages),
            None,
            Some(Path::new("/home/user/proj")),
        );
        (layout.slot_dir(&parent_key), layout.slot_dir(&child_key))
    };

    let (parent_a, child_a) = slots_for("../react-a");
    let (parent_b, child_b) = slots_for("../react-b");
    assert_ne!(child_a, child_b);
    assert_ne!(parent_a, parent_b);
}
#[test]
fn link_dependency_alias_participates_in_the_slot_hash() {
    let key: PackageKey = "consumer@1.0.0".parse().unwrap();
    let packages = HashMap::from([(key.without_peer(), registry_metadata("CONSUMER"))]);
    let config = make_config(
        true,
        PathBuf::from("/tmp/proj/node_modules/.pnpm"),
        PathBuf::from("/tmp/store/links"),
    );
    let slot_for = |alias: &str| {
        let snapshots = HashMap::from([(key.clone(), snapshot_with_link(alias, "../shared"))]);
        VirtualStoreLayout::new(
            &config,
            None,
            Some(&snapshots),
            Some(&packages),
            None,
            Some(Path::new("/home/user/proj")),
        )
        .slot_dir(&key)
    };

    assert_ne!(slot_for("linked"), slot_for("renamed"));
}
/// The link scope applies only to snapshots that actually carry a
/// `link:` dependency: every other slot has to keep hashing exactly as
/// it did before, or an upgrade would re-materialize the whole store.
#[test]
fn snapshots_without_link_deps_keep_their_slot() {
    let key: PackageKey = "react-dom@18.3.1".parse().unwrap();
    let mut snapshots = HashMap::new();
    snapshots.insert(key.clone(), SnapshotEntry::default());
    let mut packages = HashMap::new();
    packages.insert(
        key.without_peer(),
        package_metadata(
            LockfileResolution::Tarball(TarballResolution {
                tarball: "https://registry.npmjs.org/react-dom/-/react-dom-18.3.1.tgz".to_string(),
                integrity: None,
                revision: None,
                git_hosted: None,
                path: None,
            }),
            Some("18.3.1"),
        ),
    );
    let config = make_config(
        true,
        PathBuf::from("/tmp/proj/node_modules/.pnpm"),
        PathBuf::from("/tmp/store/links"),
    );
    let slot_in = |lockfile_dir: &str| {
        VirtualStoreLayout::new(
            &config,
            None,
            Some(&snapshots),
            Some(&packages),
            None,
            Some(Path::new(lockfile_dir)),
        )
        .slot_dir(&key)
    };

    assert_eq!(slot_in("/home/user/a"), slot_in("/home/user/b"));
}
/// `collect_injected_deps` maps each `file:` snapshot's source path to
/// its slot package dir (lockfile-relative), skipping registry
/// snapshots and skipped `file:` snapshots, and aggregating all peer
/// variants of one source project under one key.
#[test]
fn collect_injected_deps_maps_file_snapshots_to_slots() {
    let lockfile_dir = std::path::Path::new("/ws");
    let layout = super::super::VirtualStoreLayout::legacy("/ws/node_modules/.pnpm", 120);

    let variant_a: PackageKey = "@scope/comp2@file:comp2(react@16.14.0)".parse().unwrap();
    let variant_b: PackageKey = "@scope/comp2@file:comp2(react@17.0.2)".parse().unwrap();
    let other: PackageKey = "@scope/comp3@file:./comp3".parse().unwrap();
    let registry: PackageKey = "react@16.14.0".parse().unwrap();
    let skipped_key: PackageKey = "@scope/skipped@file:skipped".parse().unwrap();

    let mut snapshots = HashMap::new();
    for key in [&variant_a, &variant_b, &other, &registry, &skipped_key] {
        snapshots.insert(key.clone(), SnapshotEntry::default());
    }
    // A `file:` tarball snapshot: present in `snapshots` but with a
    // tarball resolution, must NOT be treated as an injected project.
    let tarball_key: PackageKey = "tar-dep@file:vendor/dep.tgz".parse().unwrap();
    snapshots.insert(tarball_key, SnapshotEntry::default());
    let mut packages = HashMap::new();
    for key in [&variant_a, &variant_b, &other, &skipped_key] {
        packages.insert(
            key.without_peer(),
            PackageMetadata {
                specifiers: None,
                resolution: DirectoryResolution { directory: key.suffix.version().to_string() }
                    .into(),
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
            },
        );
    }
    let mut skipped = crate::SkippedSnapshots::new();
    skipped.insert_installability(skipped_key);

    let injected = super::super::collect_injected_deps(
        &layout,
        lockfile_dir,
        LockfileEntries { packages: Some(&packages), snapshots: Some(&snapshots) },
        &skipped,
        None,
    );

    assert_eq!(injected.len(), 2, "registry + skipped snapshots must not appear: {injected:?}");
    let comp2 = &injected["comp2"];
    assert_eq!(comp2.len(), 2, "both peer variants of comp2 must be present");
    for target in comp2 {
        assert!(
            target.starts_with("node_modules/.pnpm/")
                && target.ends_with("/node_modules/@scope/comp2"),
            "target must be a lockfile-relative slot package dir; got {target:?}",
        );
    }
    // A `file:./comp3` source normalizes to the importer id `comp3`.
    assert_eq!(injected["comp3"].len(), 1);

    // No snapshots section → empty map.
    assert!(
        super::super::collect_injected_deps(
            &layout,
            lockfile_dir,
            LockfileEntries { packages: Some(&packages), snapshots: None },
            &skipped,
            None,
        )
        .is_empty(),
    );

    // Hoisted mode: targets come from the walker's hoisted locations
    // (keyed by full depPath), not from virtual-store slots; entries
    // the walker never placed are dropped.
    let mut hoisted = std::collections::BTreeMap::new();
    hoisted.insert(variant_a.to_string(), vec!["node_modules/@scope/comp2".to_string()]);
    let injected_hoisted = super::super::collect_injected_deps(
        &layout,
        lockfile_dir,
        LockfileEntries { packages: Some(&packages), snapshots: Some(&snapshots) },
        &skipped,
        Some(&hoisted),
    );
    assert_eq!(injected_hoisted.len(), 1, "unplaced sources dropped: {injected_hoisted:?}");
    assert_eq!(injected_hoisted["comp2"], vec!["node_modules/@scope/comp2".to_string()]);
}
/// Digests taken from pnpm's own `iterateHashedGraphNodes` over the
/// same graph. Both CLIs share one global virtual store, so a snapshot
/// inside a dependency cycle has to land on the same slot whichever of
/// them installed it.
#[test]
fn cyclic_gvs_slots_match_pnpm() {
    let expected = [
        ("a@1.0.0", "@/a/1.0.0/bd272542d63223ed529ce27f4e12054b6c6c74cb8836230305a5412942fb859a"),
        ("b@1.0.0", "@/b/1.0.0/550bbefdd5593893e25510ffc9b3b84a73702d1ca65bb88b07785ab7f0bfed71"),
        ("m@1.0.0", "@/m/1.0.0/6de9d6a3ba789d4d34ee89a6aa6437d6d681c1fa6baa074f657b7e9ce8407250"),
        ("n@1.0.0", "@/n/1.0.0/8acdbf8980591330320110496c50042c6bd062acc674cb336465dcdd7b86a131"),
        ("p@1.0.0", "@/p/1.0.0/ae8419e6382fec84acca7dbe4d75968111aa86e4aaa01adc2d67d1177600fb1c"),
        ("q@1.0.0", "@/q/1.0.0/8689d87400f1e84873127e5f2b181133c134d4884dcdf51c825ef72d54d00b8c"),
        ("x@1.0.0", "@/x/1.0.0/c14012d285f39faca5f91a9b8a86bbdfcbb42be0c77199e7b2ba3b236e9395ce"),
        ("y@1.0.0", "@/y/1.0.0/869923572f0196f91568fc2f2b3550ae47b4f27df0cce9f44b2e71b8ec8d4ff8"),
    ];
    assert_eq!(
        cyclic_slot_suffixes(),
        expected
            .iter()
            .map(|(key, suffix)| ((*key).to_string(), (*suffix).to_string()))
            .collect::<Vec<_>>(),
    );
}
/// The `HashMap`s a lockfile parses into iterate in a different order
/// on every run, so a layout that walked them directly would move a
/// cycle's slots around and make each repeat install re-import whatever
/// landed on a fresh one ([pnpm/pnpm#13316](https://github.com/pnpm/pnpm/issues/13316)).
#[test]
fn cyclic_gvs_slots_are_stable_across_runs() {
    let first = cyclic_slot_suffixes();
    for _ in 0..64 {
        assert_eq!(cyclic_slot_suffixes(), first);
    }
}

/// A `variations` resolution is identified by the archive the platform
/// selects, so projects that prepare different platforms get different slots.
#[test]
fn a_variations_resolution_is_identified_by_the_selected_archive() {
    use pnpm_lockfile::{
        PkgIdWithPatchHash,
        PlatformAssetResolution,
        PlatformAssetTarget,
        PlatformSelector,
        VariationsResolution,
    };

    let x64 = format!("sha512-{}==", "A".repeat(86));
    let arm64 = format!("sha512-{}==", "B".repeat(86));
    let variant = |cpu: &str, digest: &str| PlatformAssetResolution {
        resolution: LockfileResolution::Registry(RegistryResolution {
            integrity: digest.parse().expect("parse integrity"),
            revision: None,
        }),
        targets: vec![PlatformAssetTarget { os: "linux".into(), cpu: cpu.into(), libc: None }],
    };
    let resolution = LockfileResolution::Variations(VariationsResolution {
        variants: vec![variant("x64", &x64), variant("arm64", &arm64)],
    });
    let id = PkgIdWithPatchHash::from("node@22.0.0".to_string());
    let identified_on = |cpu: &str| {
        let platform = PlatformSelector { os: "linux".into(), cpu: cpu.into(), libc: None };
        super::super::graph_hash::create_full_pkg_id(&id, Some(&resolution), &platform)
    };

    assert_eq!(identified_on("x64"), format!("node@22.0.0:{x64}"));
    assert_eq!(identified_on("arm64"), format!("node@22.0.0:{arm64}"));
}

#[test]
fn a_crate_tool_slot_is_named_after_its_build_inputs() {
    use pnpm_lockfile::{
        PkgIdWithPatchHash,
        PlatformSelector,
    };

    struct FakeBuilder;
    impl pnpm_crate_tool::CrateToolBuilder for FakeBuilder {
        fn resolve<'a>(
            &'a self,
            _name: &'a str,
            _requirement: &'a str,
        ) -> pnpm_crate_tool::BuilderFuture<'a, pnpm_crate_tool::ResolvedCrateTool> {
            Box::pin(async { unreachable!("the slot identity resolves nothing") })
        }

        fn latest_versions<'a>(
            &'a self,
            _name: &'a str,
            _requirements: &'a [&'a str],
        ) -> pnpm_crate_tool::BuilderFuture<'a, Vec<Option<String>>> {
            Box::pin(async { unreachable!("the slot identity resolves nothing") })
        }

        fn build<'a>(
            &'a self,
            _tool: pnpm_crate_tool::LockedCrateTool<'a>,
        ) -> pnpm_crate_tool::BuilderFuture<'a, std::path::PathBuf> {
            Box::pin(async { unreachable!("the slot identity builds nothing") })
        }

        fn build_inputs(&self) -> String {
            "fake-inputs".to_string()
        }
    }
    pnpm_crate_tool::set_builder(std::sync::Arc::new(FakeBuilder));
    let integrity: ssri::Integrity =
        "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=".parse().unwrap();
    let resolution =
        LockfileResolution::Crate(pnpm_lockfile::CrateResolution { integrity: integrity.clone() });
    let id = PkgIdWithPatchHash::from("fake-tool@crate:1.0.0".to_string());
    let platform = PlatformSelector { os: "linux".into(), cpu: "x64".into(), libc: None };

    assert_eq!(
        super::super::graph_hash::create_full_pkg_id(&id, Some(&resolution), &platform),
        format!("fake-tool@crate:1.0.0:{integrity}:fake-inputs"),
    );
}

#[test]
fn a_python_tool_slot_is_named_after_its_wheels_its_python_and_its_build_inputs() {
    use pnpm_lockfile::PypiResolution;

    struct FakeBuilder;
    impl pnpm_pypi_tool::PypiToolBuilder for FakeBuilder {
        fn resolve<'a>(
            &'a self,
            _name: &'a str,
            _specifiers: &'a str,
        ) -> pnpm_pypi_tool::BuilderFuture<'a, pnpm_pypi_tool::ResolvedPypiTool> {
            Box::pin(async { unreachable!("the slot identity resolves nothing") })
        }

        fn build<'a>(
            &'a self,
            _tool: pnpm_pypi_tool::LockedPypiTool<'a>,
        ) -> pnpm_pypi_tool::BuilderFuture<'a, std::path::PathBuf> {
            Box::pin(async { unreachable!("the slot identity installs nothing") })
        }

        fn build_inputs(&self) -> String {
            "fake-inputs".to_string()
        }
    }
    pnpm_pypi_tool::set_builder(std::sync::Arc::new(FakeBuilder));
    let wheel = |file_name: &str| {
        PypiResolution::new(
            file_name.to_string(),
            format!("https://files.example.test/{file_name}"),
            "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=".parse().unwrap(),
        )
    };
    let key: PackageKey = "fake-tool@pypi:1.0".parse().unwrap();
    let identified_with = |file_names: &[&str], python: &str| {
        let wheels = file_names
            .iter()
            .copied()
            .map(wheel)
            .collect();
        let resolution = pnpm_pypi_tool::wheel_resolution(wheels).expect("a resolution");
        let mut metadata = package_metadata(resolution, None);
        metadata.engines = Some(HashMap::from([("python".to_string(), python.to_string())]));
        let packages = HashMap::from([(key.clone(), metadata)]);
        let snapshots = HashMap::from([(key.clone(), SnapshotEntry::default())]);
        let graph = super::super::graph_hash::lockfile_to_dep_graph(
            &snapshots,
            Some(&packages),
            None,
            &crate::host_platform_selector(),
        );
        graph[&key.to_string()].full_pkg_id.clone()
    };

    let pure = ["fake_tool-1.0-py3-none-any.whl"];
    let slot = identified_with(&pure, "3.13");
    assert!(slot.starts_with("fake-tool@pypi:1.0:"), "{slot}");
    assert!(slot.ends_with(":fake-inputs:python-3.13"), "{slot}");
    assert_eq!(slot, identified_with(&pure, "3.13"));
    assert_ne!(slot, identified_with(&pure, "3.12"));
    assert_ne!(slot, identified_with(&["fake_tool-1.0-py2.py3-none-any.whl"], "3.13"));

    let native = ["fake_tool-1.0-cp313-cp313-win_amd64.whl", "fake_tool-1.0-cp313-cp313-win32.whl"];
    let slot = identified_with(&native, "3.13");
    assert!(slot.ends_with(":fake-inputs:python-3.13"), "{slot}");
    assert_ne!(slot, identified_with(&native[..1], "3.13"));
}
