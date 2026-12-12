use super::{
    filter_unused_config_dep_patches,
    lockfile_patched_dependency_hashes,
};
use pnpm_config::Config;
use pnpm_lockfile::Lockfile;
use pnpm_workspace::{
    Delegation,
    Include,
    IncludeSource,
    Ownership,
    SettingSlot,
    WorkspaceIncludes,
};
use std::{
    collections::BTreeMap,
    sync::Arc,
};

fn config_with_includes(workspace_dir: &std::path::Path) -> Config {
    Config {
        workspace_dir: Some(workspace_dir.to_path_buf()),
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
    let mut patched = indexmap::IndexMap::new();
    patched.insert("local-pkg@1.0.0".to_string(), "./patches/local-pkg@1.0.0.patch".to_string());
    patched.insert(
        "used-sec@1.0.0".to_string(),
        "node_modules/.pnpm-config/@pnpm/security-patches/patches/used-sec.patch".to_string(),
    );
    patched.insert(
        "unused-sec@1.0.0".to_string(),
        "node_modules/.pnpm-config/@pnpm/security-patches/patches/unused-sec.patch".to_string(),
    );
    config.patched_dependencies = Some(patched);

    let mut lockfile = parse_lockfile(
        "lockfileVersion: '9.0'\nsnapshots:\n  used-sec@1.0.0(patch_hash=hash_used): {}\n",
    );
    lockfile.patched_dependencies = Some(BTreeMap::from([
        ("local-pkg@1.0.0".to_string(), "hash_local".to_string()),
        ("used-sec@1.0.0".to_string(), "hash_used".to_string()),
        ("unused-sec@1.0.0".to_string(), "hash_unused".to_string()),
    ]));

    filter_unused_config_dep_patches(&config, &mut lockfile);
    assert_eq!(
        lockfile.patched_dependencies,
        Some(BTreeMap::from([
            ("local-pkg@1.0.0".to_string(), "hash_local".to_string()),
            ("used-sec@1.0.0".to_string(), "hash_used".to_string()),
        ])),
    );
}

#[test]
fn lockfile_patched_dependency_hashes_skips_unrelated_config_dep_patches() {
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
            "unused-sec@1.0.0".to_string(),
            // Intentionally missing on disk: must not be read or hashed.
            "node_modules/.pnpm-config/@pnpm/security-patches/patches/missing.patch".to_string(),
        ),
    ]));

    let lockfile = parse_lockfile(
        "lockfileVersion: '9.0'\npackages:\n  used-sec@1.0.0:\n    resolution: {integrity: sha512-x}\n",
    );

    let hashes = lockfile_patched_dependency_hashes(&config, &lockfile)
        .expect("hash matching patches")
        .expect("non-empty hashes");
    assert!(hashes.contains_key("local-pkg@1.0.0"));
    assert!(hashes.contains_key("used-sec@1.0.0"));
    assert!(!hashes.contains_key("unused-sec@1.0.0"));
}
