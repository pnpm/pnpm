use super::{
    filter_unused_config_dep_patches,
    lockfile_patched_dependency_hashes,
};
use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use pnpm_patching::UnusedPatchPolicy;
use pnpm_workspace::{
    Delegation,
    Include,
    IncludeSource,
    Ownership,
    SettingSlot,
    WorkspaceIncludes,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    sync::Arc,
};

fn config_with_includes(workspace_dir: &std::path::Path) -> Config {
    Config {
        workspace_dir: Some(workspace_dir.to_path_buf()),
        unused_patch_policy: UnusedPatchPolicy::Ignore,
        workspace_includes: Some(Arc::new(WorkspaceIncludes {
            includes: vec![Include {
                source: IncludeSource::Package("@pnpm/security-patches".to_string()),
                delegation: Delegation::Listed(vec![SettingSlot::Setting(
                    "patchedDependencies".to_string(),
                )]),
            }],
            fragments: indexmap::IndexMap::new(),
            package_entries: indexmap::IndexMap::new(),
            ownership: Ownership::default(),
        })),
        ..Config::default()
    }
}

fn parse_lockfile(source: &str) -> Lockfile {
    serde_saphyr::from_str(source).expect("parse lockfile")
}

#[test]
fn filter_unused_config_dep_patches_omits_unused_and_keeps_applied_and_local() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut config = config_with_includes(dir.path());
    config.patched_dependencies = Some(indexmap::IndexMap::from([
        ("local-pkg@1.0.0".to_string(), "./patches/local-pkg@1.0.0.patch".to_string()),
        (
            "used-sec@1.0.0".to_string(),
            "node_modules/.pnpm-config/@pnpm/security-patches/patches/used-sec.patch".to_string(),
        ),
        (
            "used-sec".to_string(),
            "node_modules/.pnpm-config/@pnpm/security-patches/patches/used-sec-all.patch"
                .to_string(),
        ),
        (
            "unused-sec@1.0.0".to_string(),
            "node_modules/.pnpm-config/@pnpm/security-patches/patches/unused-sec.patch".to_string(),
        ),
        (
            "strict-unused@1.0.0".to_string(),
            "node_modules/.pnpm-config/@pnpm/security-patches/patches/strict.patch".to_string(),
        ),
    ]));
    config.unused_patch_policies = HashMap::from([
        ("strict-unused@1.0.0".to_string(), UnusedPatchPolicy::Error),
        ("used-sec".to_string(), UnusedPatchPolicy::Prune),
    ]);

    let mut lockfile = parse_lockfile(concat!(
        "lockfileVersion: '9.0'\n",
        "packages:\n",
        "  used-sec@1.0.0:\n",
        "    resolution: {integrity: sha512-a}\n",
        "  unused-sec@2.0.0:\n",
        "    resolution: {integrity: sha512-b}\n",
        "snapshots:\n",
        "  used-sec@1.0.0(patch_hash=hash_used): {}\n",
        "  unused-sec@2.0.0: {}\n",
    ));
    lockfile.patched_dependencies = Some(BTreeMap::from([
        ("local-pkg@1.0.0".to_string(), "hash_local".to_string()),
        ("used-sec@1.0.0".to_string(), "hash_used".to_string()),
        ("used-sec".to_string(), "hash_used".to_string()),
        ("unused-sec@1.0.0".to_string(), "hash_unused".to_string()),
        ("strict-unused@1.0.0".to_string(), "hash_strict".to_string()),
    ]));

    filter_unused_config_dep_patches(&config, &mut lockfile);
    assert_eq!(
        lockfile.patched_dependencies,
        Some(BTreeMap::from([
            ("local-pkg@1.0.0".to_string(), "hash_local".to_string()),
            ("strict-unused@1.0.0".to_string(), "hash_strict".to_string()),
            ("used-sec@1.0.0".to_string(), "hash_used".to_string()),
        ])),
    );
}

#[test]
fn lockfile_patched_dependency_hashes_matches_exact_applied_selectors_only() {
    let dir = tempfile::tempdir().expect("temp dir");
    let local_patch = dir.path().join("patches/local-pkg.patch");
    let used_patch =
        dir.path().join("node_modules/.pnpm-config/@pnpm/security-patches/patches/used.patch");
    std::fs::create_dir_all(local_patch.parent().unwrap()).unwrap();
    std::fs::create_dir_all(used_patch.parent().unwrap()).unwrap();
    std::fs::write(&local_patch, "diff local").unwrap();
    std::fs::write(&used_patch, "diff used").unwrap();

    let mut config = config_with_includes(dir.path());
    config.patched_dependencies = Some(indexmap::IndexMap::from([
        ("local-pkg@1.0.0".to_string(), "./patches/local-pkg.patch".to_string()),
        (
            "used-sec@1.0.0".to_string(),
            "node_modules/.pnpm-config/@pnpm/security-patches/patches/used.patch".to_string(),
        ),
        (
            // Same package name is installed at 2.0.0, but 1.0.0 does not match and is
            // unused: ignore, so it must not be read, hashed, or expected in the lockfile.
            "other-ver@1.0.0".to_string(),
            "node_modules/.pnpm-config/@pnpm/security-patches/patches/missing.patch".to_string(),
        ),
    ]));

    let lockfile = parse_lockfile(concat!(
        "lockfileVersion: '9.0'\n",
        "packages:\n",
        "  used-sec@1.0.0:\n",
        "    resolution: {integrity: sha512-x}\n",
        "  other-ver@2.0.0:\n",
        "    resolution: {integrity: sha512-y}\n",
        "snapshots:\n",
        "  used-sec@1.0.0(patch_hash=hash_used): {}\n",
        "  other-ver@2.0.0: {}\n",
    ));

    let hashes = lockfile_patched_dependency_hashes(&config, &lockfile)
        .expect("hash matching patches")
        .expect("non-empty hashes");
    assert!(hashes.contains_key("local-pkg@1.0.0"), "hashes: {hashes:?}");
    assert!(hashes.contains_key("used-sec@1.0.0"), "hashes: {hashes:?}");
    assert!(!hashes.contains_key("other-ver@1.0.0"), "hashes: {hashes:?}");
}

#[test]
fn lockfile_patched_dependency_hashes_keeps_legacy_recorded_unused_config_dep_patches() {
    let dir = tempfile::tempdir().expect("temp dir");
    let legacy_patch =
        dir.path().join("node_modules/.pnpm-config/@pnpm/security-patches/patches/legacy.patch");
    std::fs::create_dir_all(legacy_patch.parent().unwrap()).unwrap();
    std::fs::write(&legacy_patch, "diff legacy").unwrap();

    let mut config = config_with_includes(dir.path());
    config.patched_dependencies = Some(indexmap::IndexMap::from([(
        "legacy-unused@1.0.0".to_string(),
        "node_modules/.pnpm-config/@pnpm/security-patches/patches/legacy.patch".to_string(),
    )]));

    let lockfile = parse_lockfile(concat!(
        "lockfileVersion: '9.0'\n",
        "patchedDependencies:\n",
        "  legacy-unused@1.0.0: some-hash\n",
    ));

    let hashes = lockfile_patched_dependency_hashes(&config, &lockfile)
        .expect("hash legacy recorded patch")
        .expect("non-empty hashes");
    assert!(hashes.contains_key("legacy-unused@1.0.0"), "hashes: {hashes:?}");
}
