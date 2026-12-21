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

fn assert_manifests_eq(batched: Option<&str>, seq: Option<&str>) {
    eprintln!("batched:\n{}", batched.unwrap_or("<missing>"));
    eprintln!("sequential:\n{}", seq.unwrap_or("<missing>"));
    assert_eq!(batched, seq);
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
    assert_manifests_eq(batched.as_deref(), seq.as_deref());
    let text = batched.expect("manifest exists");
    for &(name, allowed) in entries {
        assert!(text.contains(name), "missing {name} in:\n{text}");
        if entries
            .iter()
            .rfind(|&&(item, _)| item == name)
            .is_some_and(|&(_, last)| last == allowed)
        {
            assert!(text.contains(&format!("{allowed}")), "missing {allowed} for {name}");
        }
    }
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
    assert_manifests_eq(batched.as_deref(), seq.as_deref());
    let text = batched.expect("manifest exists");
    for &name in names {
        assert!(text.contains(name), "missing {name} in:\n{text}");
    }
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
    assert_manifests_eq(batched.as_deref(), seq.as_deref());
    let text = batched.expect("manifest exists");
    for (name, _) in entries {
        assert!(text.contains(name), "missing {name} in:\n{text}");
    }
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
    assert_manifests_eq(batched.as_deref(), seq.as_deref());
    let text = batched.expect("manifest exists");
    for entries in updated.values() {
        for dep in entries.keys() {
            assert!(text.contains(dep), "missing {dep} in:\n{text}");
        }
    }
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
        Some(
            "permissions:\n  esbuild:\n    build: false\n  mid:\n    build: set this to true or false\n",
        ),
        &names,
    );
    assert_scaffold_equiv(
        Some("permissions:\n  zeta:\n    build: true\n  alpha:\n    build: false\n"),
        &names,
    );
    assert_scaffold_equiv(Some("allowBuilds: { esbuild: true }\n"), &names);
    assert_scaffold_equiv(Some("permissions: {}\n"), &names);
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
        let batched = read_manifest(&batched_dir);
        let seq = read_manifest(&seq_dir);
        assert_manifests_eq(batched.as_deref(), seq.as_deref());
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
        let batched = read_manifest(&batched_dir);
        let seq = read_manifest(&seq_dir);
        assert_manifests_eq(batched.as_deref(), seq.as_deref());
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
    let batched = read_manifest(&batched_dir);
    let seq = read_manifest(&seq_dir);
    assert_manifests_eq(batched.as_deref(), seq.as_deref());
}

#[test]
fn overlapping_replace_and_insert_with_trailing_blank_lines_do_not_panic() {
    let dir = TempDir::new().expect("temp dir");
    let blank_between = "allowBuilds:\n  a: false\n\n  z: true\n";
    seed_manifest(&dir, Some(blank_between));
    set_allow_builds(dir.path(), [("a", true), ("b", true)]).expect("replace then insert");
    let out = read_manifest(&dir).expect("manifest");
    eprintln!("replace then insert:\n{out}");
    assert_eq!(
        out,
        "allowBuilds:\n  z: true\npermissions:\n  a:\n    build: true\n  b:\n    build: true\n",
    );

    let dir_rev = TempDir::new().expect("temp dir");
    seed_manifest(&dir_rev, Some(blank_between));
    set_allow_builds(dir_rev.path(), [("b", true), ("a", true)]).expect("insert then replace");
    let out_rev = read_manifest(&dir_rev).expect("manifest");
    eprintln!("insert then replace:\n{out_rev}");
    assert_eq!(
        out_rev,
        "allowBuilds:\n  z: true\npermissions:\n  a:\n    build: true\n  b:\n    build: true\n",
    );

    let dir_eof_block = TempDir::new().expect("temp dir");
    seed_manifest(&dir_eof_block, Some("allowBuilds:\n  a: false\n\npackages:\n  - '*'\n"));
    set_allow_builds(dir_eof_block.path(), [("a", true), ("b", true)])
        .expect("replace last entry before blank line");
    let out_eof_block = read_manifest(&dir_eof_block).expect("manifest");
    eprintln!("last entry before blank line:\n{out_eof_block}");
    assert_eq!(
        out_eof_block,
        "packages:\n  - '*'\n\npermissions:\n  a:\n    build: true\n  b:\n    build: true\n",
    );

    let dir_perm = TempDir::new().expect("temp dir");
    seed_manifest(
        &dir_perm,
        Some("permissions:\n  foo:\n    skills: false\n\nallowBuilds:\n  sharp: true\n"),
    );
    set_permissions(
        dir_perm.path(),
        [
            ("foo", PermissionValue::Skills(SkillsPermission::All(true))),
            ("sharp", PermissionValue::Build(true)),
            ("zzz", PermissionValue::Build(true)),
        ],
    )
    .expect("permissions replace + insert + remove allowBuilds");
    let out_perm = read_manifest(&dir_perm).expect("manifest");
    eprintln!("permissions clamped eof:\n{out_perm}");
    assert_eq!(
        out_perm,
        "permissions:\n  foo:\n    skills: true\n  sharp:\n    build: true\n  zzz:\n    build: true\n",
    );
}

#[test]
fn nested_flow_preserves_custom_spacing_and_fallbacks_batch_cleanly() {
    let flow_dir = TempDir::new().expect("temp dir");
    seed_manifest(&flow_dir, Some("catalogs: { a: { x: 1.0.0 },   b: { y: 2.0.0 } }\n"));
    let flow_updated = catalogs(&[("a", &[("x", "^1.1.0")])]);
    update_workspace_manifest(
        flow_dir.path(),
        &UpdateWorkspaceManifestOptions {
            updated_catalogs: Some(&flow_updated),
            ..Default::default()
        },
    )
    .expect("nested flow update");
    let flow_out = read_manifest(&flow_dir).expect("manifest");
    eprintln!("nested flow:\n{flow_out}");
    assert_eq!(flow_out, "catalogs: { a: { x: ^1.1.0 },   b: { y: 2.0.0 } }\n");

    let fallback_manifest = concat!(
        "catalog:\n",
        "  'a: b': |\n",
        "    ^0.9.0\n",
        "  alpha: |\n",
        "    ^1.0.0\n",
        "  beta: &b ^2.0.0\n",
        "  delta: >\n",
        "    ^3.0.0\n",
        "  epsilon: !custom ^4.0.0\n",
        "  gamma: *b\n",
    );
    assert_catalogs_equiv(
        Some(fallback_manifest),
        &catalogs(&[(
            "default",
            &[
                ("a: b", "^0.9.1"),
                ("alpha", "^1.1.0"),
                ("beta", "^2.1.0"),
                ("delta", "^3.1.0"),
                ("epsilon", "^4.1.0"),
                ("zeta", "1.0.0"),
            ],
        )]),
    );
    let alias_dir = TempDir::new().expect("temp dir");
    seed_manifest(&alias_dir, Some(fallback_manifest));
    update_workspace_manifest(
        alias_dir.path(),
        &UpdateWorkspaceManifestOptions {
            updated_catalogs: Some(&catalogs(&[(
                "default",
                &[("alpha", "^1.1.0"), ("beta", "^2.1.0")],
            )])),
            ..Default::default()
        },
    )
    .expect("update anchored fallback entry");
    let alias_out = read_manifest(&alias_dir).expect("manifest");
    eprintln!("anchored fallback:\n{alias_out}");
    let parsed_alias: serde_json::Value = serde_saphyr::from_str(&alias_out).expect("valid yaml");
    assert_eq!(parsed_alias["catalog"]["beta"], "^2.1.0");
    assert_eq!(parsed_alias["catalog"]["gamma"], "^2.0.0");

    let patch_dir = TempDir::new().expect("temp dir");
    seed_manifest(
        &patch_dir,
        Some(concat!(
            "patchedDependencies:\n",
            "  a@1.0.0:\n",
            "    path: patches/a.patch\n",
            "    unused: ignore\n",
            "\n",
            "  z@1.0.0: patches/z.patch\n",
        )),
    );
    let mixed_patches = IndexMap::from([
        ("a@1.0.0".to_string(), "patches/a-new.patch".to_string()),
        ("b@1.0.0".to_string(), "patches/b.patch".to_string()),
        ("z@1.0.0".to_string(), "patches/z.patch".to_string()),
    ]);
    set_patched_dependencies(patch_dir.path(), &mixed_patches).expect("mixed patches");
    let patch_out = read_manifest(&patch_dir).expect("manifest");
    eprintln!("mixed patches:\n{patch_out}");
    assert_eq!(
        patch_out,
        concat!(
            "patchedDependencies:\n",
            "  a@1.0.0:\n",
            "    path: patches/a-new.patch\n",
            "    unused: ignore\n",
            "  b@1.0.0: patches/b.patch\n",
            "\n",
            "  z@1.0.0: patches/z.patch\n",
        ),
    );

    let no_eof_nl_dir = TempDir::new().expect("temp dir");
    seed_manifest(&no_eof_nl_dir, Some("allowBuilds:\n  esbuild: false"));
    set_allow_builds(no_eof_nl_dir.path(), [("esbuild", true), ("sharp", false)])
        .expect("replace eof without newline then insert");
    let no_eof_nl_out = read_manifest(&no_eof_nl_dir).expect("manifest");
    eprintln!("no eof newline replace+insert:\n{no_eof_nl_out}");
    assert_eq!(
        no_eof_nl_out,
        "permissions:\n  esbuild:\n    build: true\n  sharp:\n    build: false\n",
    );

    let null_comment_dir = TempDir::new().expect("temp dir");
    seed_manifest(&null_comment_dir, Some("configDependencies:\n  foo: # retained comment\n"));
    set_config_dependencies(null_comment_dir.path(), [("foo", "1.0.0")])
        .expect("replace null config entry with comment");
    let null_comment_out = read_manifest(&null_comment_dir).expect("manifest");
    eprintln!("null comment replacement:\n{null_comment_out}");
    assert_eq!(null_comment_out, "configDependencies:\n  foo: 1.0.0 # retained comment\n");
}
