use std::fs;

use indexmap::IndexMap;
use pnpm_catalogs_types::Catalogs;
use pnpm_config::{
    AllowBuild,
    PackagePermissions,
    SkillsPermission,
};
use tempfile::TempDir;

use super::{
    UpdateWorkspaceManifestOptions,
    WORKSPACE_MANIFEST_FILENAME,
    catalogs,
    update_workspace_manifest,
};
use crate::{
    PermissionValue,
    scaffold_allow_builds,
    set_allow_builds,
    set_config_dependencies,
    set_global_packages_permissions,
    set_overrides,
    set_patched_dependencies,
    set_permissions,
};

fn read_manifest(dir: &TempDir) -> Option<String> {
    fs::read_to_string(dir.path().join(WORKSPACE_MANIFEST_FILENAME)).ok()
}

fn seed_manifest(dir: &TempDir, original: Option<&str>) {
    if let Some(text) = original {
        fs::write(dir.path().join(WORKSPACE_MANIFEST_FILENAME), text).expect("seed manifest");
    }
}

fn assert_allow_builds_equiv(original: Option<&str>, entries: &[(&str, bool)]) {
    let batched_dir = TempDir::new().expect("temp dir");
    seed_manifest(&batched_dir, original);
    set_allow_builds(batched_dir.path(), entries.iter().copied()).expect("batched");

    let seq_dir = TempDir::new().expect("temp dir");
    seed_manifest(&seq_dir, original);
    for &entry in entries {
        set_allow_builds(seq_dir.path(), [entry]).expect("single");
    }

    let batched = read_manifest(&batched_dir);
    let seq = read_manifest(&seq_dir);
    assert_eq!(batched, seq);
}

fn assert_scaffold_equiv(original: Option<&str>, names: &[&str]) {
    let batched_dir = TempDir::new().expect("temp dir");
    seed_manifest(&batched_dir, original);
    scaffold_allow_builds(batched_dir.path(), names.iter().copied()).expect("batched");

    let seq_dir = TempDir::new().expect("temp dir");
    seed_manifest(&seq_dir, original);
    for &name in names {
        scaffold_allow_builds(seq_dir.path(), [name]).expect("single");
    }

    let batched = read_manifest(&batched_dir);
    let seq = read_manifest(&seq_dir);
    assert_eq!(batched, seq);
}

fn assert_permissions_equiv(original: Option<&str>, entries: &[(&str, PermissionValue)]) {
    let batched_dir = TempDir::new().expect("temp dir");
    seed_manifest(&batched_dir, original);
    set_permissions(
        batched_dir.path(),
        entries
            .iter()
            .map(|(name, value)| (*name, value.clone())),
    )
    .expect("batched");

    let seq_dir = TempDir::new().expect("temp dir");
    seed_manifest(&seq_dir, original);
    for (name, value) in entries {
        set_permissions(seq_dir.path(), [(*name, value.clone())]).expect("single");
    }

    let batched = read_manifest(&batched_dir);
    let seq = read_manifest(&seq_dir);
    assert_eq!(batched, seq);
}

fn assert_catalogs_equiv(original: Option<&str>, updated: &Catalogs) {
    let batched_dir = TempDir::new().expect("temp dir");
    seed_manifest(&batched_dir, original);
    update_workspace_manifest(
        batched_dir.path(),
        &UpdateWorkspaceManifestOptions { updated_catalogs: Some(updated), ..Default::default() },
    )
    .expect("batched");

    let seq_dir = TempDir::new().expect("temp dir");
    seed_manifest(&seq_dir, original);
    for (catalog_name, entries) in updated {
        for (dep, spec) in entries {
            let single = Catalogs::from([(
                catalog_name.clone(),
                std::collections::BTreeMap::from([(dep.clone(), spec.clone())]),
            )]);
            update_workspace_manifest(
                seq_dir.path(),
                &UpdateWorkspaceManifestOptions {
                    updated_catalogs: Some(&single),
                    ..Default::default()
                },
            )
            .expect("single");
        }
    }

    let batched = read_manifest(&batched_dir);
    let seq = read_manifest(&seq_dir);
    assert_eq!(batched, seq);
}

#[test]
fn allow_builds_batch_matches_single_entry_writes() {
    let entries = [
        ("zeta", true),
        ("@scope/pkg", false),
        ("esbuild", true),
        ("foo@https://example.com/foo.tgz", true),
        ("esbuild", false),
        ("alpha", true),
    ];
    let sorted_existing = concat!(
        "packages:\n  - \"apps/*\"\n\n",
        "allowBuilds:\n",
        "  # keep comment\n",
        "  '@scope/pkg': true\n",
        "  esbuild: set this to true or false # why\n",
        "  'foo@https://example.com/foo.tgz': false\n",
        "  mid: true\n",
    );
    let unordered_existing = "allowBuilds:\n  zebra: true\n  apple: false\n";
    let flow_existing = "allowBuilds: { esbuild: false, 'alpha': true } # inline\n";
    let empty_body_eof = "allowBuilds:";
    let packages_edge = [("zeta", true), ("packages", true), ("alpha", false)];

    assert_allow_builds_equiv(None, &entries);
    assert_allow_builds_equiv(Some("packages:\n  - '*'\n"), &entries);
    assert_allow_builds_equiv(Some(sorted_existing), &entries);
    assert_allow_builds_equiv(Some(unordered_existing), &entries);
    assert_allow_builds_equiv(Some(flow_existing), &entries);
    assert_allow_builds_equiv(Some("allowBuilds: {}\n"), &entries);
    assert_allow_builds_equiv(Some(empty_body_eof), &entries);
    assert_allow_builds_equiv(Some("allowBuilds:\n"), &packages_edge);
    assert_allow_builds_equiv(Some("allowBuilds:\n  q: true\n"), &packages_edge);
    assert_allow_builds_equiv(
        Some("allowBuilds:\n  # c\n  zebra: true"),
        &[("apple", false), ("zz", true)],
    );
}

#[test]
fn scaffold_allow_builds_batch_matches_single_entry_writes() {
    let names = ["zeta", "esbuild", "@scope/pkg", "alpha", "esbuild"];
    assert_scaffold_equiv(None, &names);
    assert_scaffold_equiv(Some("packages:\n  - '*'\n"), &names);
    assert_scaffold_equiv(
        Some("allowBuilds:\n  # note\n  esbuild: false\n  mid: set this to true or false\n"),
        &names,
    );
    assert_scaffold_equiv(Some("allowBuilds:\n  zeta: true\n  alpha: false\n"), &names);
    assert_scaffold_equiv(Some("allowBuilds: { esbuild: true }\n"), &names);
    assert_scaffold_equiv(Some("allowBuilds: {}\n"), &names);
}

#[test]
fn permissions_batch_matches_single_entry_writes() {
    let build_true = PermissionValue::Build(true);
    let build_false = PermissionValue::Build(false);
    let skills_all = PermissionValue::Skills(SkillsPermission::All(true));
    let skills_chosen = PermissionValue::Skills(SkillsPermission::Chosen(vec![
        "guide".to_string(),
        "a, b".to_string(),
    ]));
    let entries = [
        ("esbuild", build_true.clone()),
        ("drizzle-kit", skills_all.clone()),
        ("drizzle-kit", build_false.clone()),
        ("@acme/kit", skills_chosen.clone()),
        ("esbuild", build_false.clone()),
        ("zzz", build_true.clone()),
    ];

    assert_permissions_equiv(
        None,
        &[
            ("esbuild", build_true.clone()),
            ("zzz", build_false.clone()),
            ("esbuild", build_false.clone()),
        ],
    );
    assert_permissions_equiv(
        None,
        &[("drizzle-kit", skills_all), ("@acme/kit", skills_chosen.clone())],
    );
    assert_permissions_equiv(
        Some(
            "allowBuilds:\n  esbuild: false\n  sharp: true\n\npermissions:\n  drizzle-kit:\n    skills:\n      - old\n",
        ),
        &entries,
    );
    assert_permissions_equiv(
        Some("permissions:\n  foo:\n    skills: true\n\nallowBuilds:\n  esbuild: false\n"),
        &[("esbuild", build_true.clone()), ("zzz", build_false.clone())],
    );
    assert_permissions_equiv(
        Some("permissions:\n  foo:\n    skills: true\n\nallowBuilds:\n  esbuild: false\n"),
        &[("zzz", build_false.clone()), ("esbuild", build_true.clone())],
    );
    assert_permissions_equiv(Some("permissions: {}\nallowBuilds:\n  esbuild: false\n"), &entries);
    assert_permissions_equiv(Some("permissions:\n  rules: {}\n  unused: ignore\n"), &entries);
    assert_permissions_equiv(
        Some(
            "permissions:\n  rules:\n    drizzle-kit:\n      skills: false # reviewed\n  unused: ignore\n",
        ),
        &entries,
    );
    assert_permissions_equiv(
        Some("permissions:\n  esbuild: { build: false } # inline\n"),
        &[("esbuild", build_true), ("esbuild", skills_chosen), ("other", build_false)],
    );
}

#[test]
fn global_packages_permissions_batch_matches_single_entry_writes() {
    let entries = [
        ("esbuild", Some(true), Some(SkillsPermission::All(false))),
        ("@scope/a", Some(false), None),
        ("sharp", None, Some(SkillsPermission::Chosen(vec!["s1".to_string()]))),
    ];
    let to_map = |items: &[(&str, Option<bool>, Option<SkillsPermission>)]| {
        items
            .iter()
            .map(|(name, build, skills)| {
                (
                    (*name).to_string(),
                    PackagePermissions {
                        build: build.map(AllowBuild::Decided),
                        skills: skills.clone(),
                        ..Default::default()
                    },
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };

    for original in [
        None,
        Some(
            "globalPackagesConfig:\n  permissions:\n    esbuild:\n      build: false # reviewed\n",
        ),
        Some("globalPackagesConfig:\n  permissions: { rules: {}, unused: ignore }\n"),
    ] {
        let batched_dir = TempDir::new().expect("temp dir");
        let batched_path = batched_dir.path().join("config.yaml");
        if let Some(text) = original {
            fs::write(&batched_path, text).expect("seed");
        }
        set_global_packages_permissions(&batched_path, &to_map(&entries)).expect("batched");

        let seq_dir = TempDir::new().expect("temp dir");
        let seq_path = seq_dir.path().join("config.yaml");
        if let Some(text) = original {
            fs::write(&seq_path, text).expect("seed");
        }
        for item in &entries {
            set_global_packages_permissions(&seq_path, &to_map(std::slice::from_ref(item)))
                .expect("single");
        }
        assert_eq!(fs::read_to_string(&batched_path).ok(), fs::read_to_string(&seq_path).ok());
    }
}

#[test]
fn catalogs_batch_matches_single_entry_writes() {
    let updated = catalogs(&[
        (
            "default",
            &[
                ("@scope/a", "^1.0.0"),
                ("react", "^19.0.0"),
                ("zeta", ">=2.0.0"),
                ("alpha", "1.2.3"),
            ],
        ),
        ("react18", &[("react", "^18.3.1"), ("react-dom", "^18.3.1")]),
        ("tools", &[("tsx", "^4.0.0"), ("vite", "^6.0.0")]),
    ]);

    assert_catalogs_equiv(None, &updated);
    assert_catalogs_equiv(
        Some(concat!(
            "packages:\n  - \"*\"\n\n",
            "catalog:\n",
            "  # pinned\n",
            "  react: \"^18.0.0\"   # keep spaces\n",
            "  zod: ^3.0.0\n\n",
            "catalogs:\n",
            "  react18:\n",
            "    react: ^18.0.0\n",
        )),
        &updated,
    );
    assert_catalogs_equiv(
        Some("catalog:\r\n  react: ^18.0.0\r\n"),
        &catalogs(&[("default", &[("react", "^19.0.0")])]),
    );
    assert_catalogs_equiv(Some("catalog:\n  react: |\n    ^18.0.0\n  zod: ^3.0.0\n"), &updated);
    assert_catalogs_equiv(
        Some("catalog:\n  react: &ver ^18.0.0\n  react-dom: *ver\n"),
        &catalogs(&[("default", &[("alpha", "1.0.0"), ("react", "^19.0.0"), ("zeta", "2.0.0")])]),
    );
    assert_catalogs_equiv(
        Some("catalog: { react: ^18.0.0 }\ncatalogs: { react18: { react: ^18.0.0 } }\n"),
        &updated,
    );
    assert_catalogs_equiv(
        Some("catalog:\n  unused: prune\n  entries: {}\n"),
        &catalogs(&[("default", &[("alpha", "1.0.0"), ("react", "^19.0.0")])]),
    );
}

#[test]
fn config_deps_overrides_and_patches_batch_match_single_entry_writes() {
    let entries = [("zeta", "^2.0.0"), ("@scope/a", "1.0.0"), ("alpha", ">=1.0.0")];

    for original in [
        None,
        Some("configDependencies:\n  mid: 1.0.0 # c\n"),
        Some("configDependencies: { mid: 1.0.0 }\n"),
    ] {
        let batched_dir = TempDir::new().expect("temp dir");
        seed_manifest(&batched_dir, original);
        set_config_dependencies(batched_dir.path(), entries).expect("batched");
        let seq_dir = TempDir::new().expect("temp dir");
        seed_manifest(&seq_dir, original);
        for item in entries {
            set_config_dependencies(seq_dir.path(), [item]).expect("single");
        }
        assert_eq!(read_manifest(&batched_dir), read_manifest(&seq_dir));
    }

    for original in [
        None,
        Some("overrides:\n  mid: 1.0.0 # c\n"),
        Some("overrides:\n  rules: {}\n  unused: warn\n"),
        Some("overrides: { mid: 1.0.0 }\n"),
    ] {
        let batched_dir = TempDir::new().expect("temp dir");
        seed_manifest(&batched_dir, original);
        set_overrides(batched_dir.path(), entries).expect("batched");
        let seq_dir = TempDir::new().expect("temp dir");
        seed_manifest(&seq_dir, original);
        for item in entries {
            set_overrides(seq_dir.path(), [item]).expect("single");
        }
        assert_eq!(read_manifest(&batched_dir), read_manifest(&seq_dir));
    }

    let patches = IndexMap::from([
        ("zeta@1.0.0".to_string(), "patches/zeta.patch".to_string()),
        ("alpha@2.0.0".to_string(), "patches/alpha.patch".to_string()),
    ]);
    let batched_dir = TempDir::new().expect("temp dir");
    seed_manifest(&batched_dir, Some("patchedDependencies:\n  mid@1.0.0: patches/mid.patch\n"));
    set_patched_dependencies(batched_dir.path(), &patches).expect("batched");
    let seq_dir = TempDir::new().expect("temp dir");
    seed_manifest(&seq_dir, Some("patchedDependencies:\n  mid@1.0.0: patches/mid.patch\n"));
    let first = IndexMap::from([("zeta@1.0.0".to_string(), "patches/zeta.patch".to_string())]);
    set_patched_dependencies(seq_dir.path(), &first).expect("single");
    set_patched_dependencies(seq_dir.path(), &patches).expect("second");
    assert_eq!(read_manifest(&batched_dir), read_manifest(&seq_dir));
}
