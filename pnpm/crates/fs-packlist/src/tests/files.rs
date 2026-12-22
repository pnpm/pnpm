use super::{
    super::packlist,
    touch,
};
use serde_json::json;
use std::fs;
use tempfile::tempdir;

#[test]
fn includes_everything_when_files_field_absent() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "index.js");
    touch(root, "lib/inner.js");

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["index.js".to_string(), "lib/inner.js".into(), "package.json".into()]);
}

#[test]
fn excludes_cruft_files_at_any_depth() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "src/file.js");
    touch(root, "src/file.js.orig");
    touch(root, ".DS_Store");
    touch(root, "npm-debug.log");
    touch(root, "package-lock.json");

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["package.json".to_string(), "src/file.js".into()]);
}

#[test]
fn empty_files_field_excludes_everything_but_always_included_files() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "README.md");
    touch(root, "LICENSE");
    touch(root, "AGENTS.md");
    touch(root, ".env");
    touch(root, "src/index.js");

    let manifest = json!({ "name": "x", "version": "0.0.0", "files": [] });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["LICENSE".to_string(), "README.md".into(), "package.json".into()]);
}

#[test]
fn files_field_restricts_to_listed_globs() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "dist/index.js");
    touch(root, "dist/sub/inner.js");
    touch(root, "src/index.ts");
    touch(root, "README.md");
    touch(root, "LICENSE");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["dist/**"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec![
            "LICENSE".to_string(),
            "README.md".into(),
            "dist/index.js".into(),
            "dist/sub/inner.js".into(),
            "package.json".into(),
        ],
        "always-included files (README/LICENSE/package.json) ship alongside the `files` glob",
    );
}

#[test]
fn files_field_always_includes_alternate_manifests_at_root() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.yaml");
    touch(root, "package.json5");
    touch(root, "dist/index.js");
    touch(root, "src/index.ts");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["dist/**"],
    });

    let out = packlist(root, &manifest).unwrap();
    assert_eq!(
        out,
        vec!["dist/index.js".to_string(), "package.json5".into(), "package.yaml".into(),],
        "always-included files (package.yaml/package.json5) ship alongside the `files` glob",
    );
}

#[test]
fn files_field_always_includes_manifest_names_case_insensitively_at_root() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "PACKAGE.YAML");
    touch(root, "Package.Json5");
    touch(root, "package.json");
    touch(root, "dist/index.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["dist/**"],
    });

    let out = packlist(root, &manifest).unwrap();
    assert_eq!(
        out,
        vec![
            "PACKAGE.YAML".to_string(),
            "Package.Json5".into(),
            "dist/index.js".into(),
            "package.json".into(),
        ],
    );
}

#[test]
fn question_mark_does_not_cross_directory() {
    // Regression: `?` matches a single non-slash byte, not arbitrary
    // characters. Without the explicit `/` guard, `a?b/index.js` would
    // incorrectly match `a/b/index.js`.
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "a/b/index.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["a?b/index.js"],
    });
    let out = packlist(root, &manifest).unwrap();

    assert!(
        !out.iter()
            .any(|path| path == "a/b/index.js"),
        "`?` must not match `/`; received {out:?}",
    );
}

#[test]
fn single_star_does_not_cross_directory() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "lib/index.js");
    touch(root, "lib/sub/inner.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["lib/*.js"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert!(out.contains(&"lib/index.js".to_string()));
    assert!(!out.contains(&"lib/sub/inner.js".to_string()));
}

#[test]
fn npmignore_excludes_listed_paths() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "index.js");
    touch(root, "test/foo.test.js");
    fs::write(root.join(".npmignore"), "test/\n").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert!(out.contains(&"index.js".to_string()));
    assert!(out.contains(&"package.json".to_string()));
    assert!(
        !out.iter()
            .any(|p| p.starts_with("test/")),
        "`.npmignore` must exclude `test/`; received {out:?}",
    );
}

#[test]
fn gitignore_excludes_when_no_npmignore() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "index.js");
    touch(root, "build/output.js");
    fs::write(root.join(".gitignore"), "build/\n").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert!(out.contains(&"index.js".to_string()));
    assert!(
        !out.iter()
            .any(|p| p.starts_with("build/")),
        "`.gitignore` must exclude `build/` when no `.npmignore` exists; received {out:?}",
    );
}

#[test]
fn ignore_files_with_a_utf8_bom_keep_their_first_rule() {
    for ignore_file in [".npmignore", ".gitignore"] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        touch(root, "package.json");
        touch(root, "index.js");
        touch(root, "secret.txt");
        fs::write(root.join(ignore_file), "\u{feff}secret.txt\n").unwrap();

        let manifest = json!({ "name": "x", "version": "0.0.0" });
        let mut out = packlist(root, &manifest).unwrap();
        out.sort();

        assert_eq!(out, ["index.js", "package.json"], "{ignore_file} starting with a BOM");
    }
}

#[test]
fn ignore_files_are_not_packed() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "index.js");
    touch(root, "lib/index.js");
    fs::write(root.join(".npmignore"), "test/\n").unwrap();
    fs::write(root.join(".gitignore"), "build/\n").unwrap();
    fs::write(root.join("lib/.npmignore"), "private.js\n").unwrap();
    fs::write(root.join("lib/.gitignore"), "out/\n").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["index.js".to_string(), "lib/index.js".into(), "package.json".into()]);
}

#[test]
fn files_field_entry_matching_an_ignore_file_packs_it() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, ".npmignore");
    touch(root, ".gitignore");
    touch(root, "lib/index.js");
    touch(root, "lib/.npmignore");
    touch(root, "lib/.gitignore");
    touch(root, "src/.gitignore");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": [".*", "lib", "src/.gitignore"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec![
            ".gitignore".to_string(),
            ".npmignore".into(),
            "lib/index.js".into(),
            "package.json".into(),
            "src/.gitignore".into(),
        ],
    );
}

#[test]
fn files_field_glob_packs_only_root_ignore_files() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, ".npmignore");
    touch(root, ".gitignore");
    touch(root, "lib/a.js");
    touch(root, "lib/.npmignore");
    touch(root, "lib/.gitignore");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["**/.gitignore", "lib/*"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec![".gitignore".to_string(), "lib/a.js".into(), "package.json".into()]);
}

#[test]
fn files_field_exclusion_naming_a_nested_ignore_file_wins() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "lib/index.js");
    touch(root, "lib/.npmignore");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["lib", "lib/.npmignore", "!lib/.npmignore"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["lib/index.js".to_string(), "package.json".into()]);
}

#[test]
fn main_or_bin_packs_an_ignore_file_only_at_the_root() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, ".gitignore");
    touch(root, "index.js");
    touch(root, "sub/.npmignore");
    touch(root, "sub/.gitignore");
    touch(root, "sub/b.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "main": "sub/.npmignore",
        "bin": { "a": ".gitignore", "b": "sub/.gitignore" },
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec![".gitignore".to_string(), "index.js".into(), "package.json".into(), "sub/b.js".into(),],
    );
}

#[test]
fn npmignore_does_not_drop_always_included_files() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "README.md");
    touch(root, "LICENSE");
    touch(root, "index.js");
    fs::write(root.join(".npmignore"), "README.md\nLICENSE\n").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let out = packlist(root, &manifest).unwrap();

    assert!(out.contains(&"README.md".to_string()), "README.md is always-included: {out:?}");
    assert!(out.contains(&"LICENSE".to_string()), "LICENSE is always-included: {out:?}");
    assert!(out.contains(&"package.json".to_string()));
    assert!(out.contains(&"index.js".to_string()));
}

#[test]
fn always_included_files_match_the_stem_with_an_extension_only() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "lib/index.js");
    for name in [
        "README",
        "readme.txt",
        "COPYING",
        "LICENSE.md",
        "Licence",
        "README_INTERNAL.md",
        "readme-dev.md",
        "LICENSES",
        "README.",
        "README.md~",
        "LICENSE.md$",
    ] {
        touch(root, name);
    }

    let manifest = json!({ "name": "x", "version": "0.0.0", "files": ["lib"] });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec![
            "COPYING".to_string(),
            "LICENSE.md".into(),
            "Licence".into(),
            "README".into(),
            "lib/index.js".into(),
            "package.json".into(),
            "readme.txt".into(),
        ],
    );
}

#[test]
fn npmignore_in_subdir_applies_to_subtree_only() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "lib/index.js");
    touch(root, "lib/internal/private.js");
    fs::write(root.join("lib/internal/.npmignore"), "private.js\n").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let out = packlist(root, &manifest).unwrap();

    assert!(out.contains(&"lib/index.js".to_string()));
    assert!(
        !out.contains(&"lib/internal/private.js".to_string()),
        "nested .npmignore must exclude `private.js`: {out:?}",
    );
}

#[test]
fn npmignore_in_parent_dir_does_not_leak_in() {
    // Regression: `ignore::WalkBuilder::parents` defaults to `true`,
    // which would let a `.gitignore` above `pkg_dir` exclude files
    // inside it. The packlist must depend only on the package
    // directory's own contents; we set `parents(false)` precisely
    // to prevent this.
    let dir = tempdir().unwrap();
    fs::write(dir.path().join(".gitignore"), "index.js\n").unwrap();
    let root = dir.path().join("pkg");
    fs::create_dir_all(&root).unwrap();
    touch(&root, "package.json");
    touch(&root, "index.js");

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let out = packlist(&root, &manifest).unwrap();

    assert!(
        out.contains(&"index.js".to_string()),
        "parent-directory .gitignore must NOT leak into the packlist: {out:?}",
    );
}

#[test]
fn always_excluded_dir_segments_only_match_vcs() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    // A dir literally named `CVS`, VCS state, must be excluded at
    // any depth.
    touch(root, "lib/CVS/Root");
    // A file whose *basename contains* `CVS` but isn't itself a VCS
    // segment, must NOT be excluded.
    touch(root, "lib/cvs-tools.txt");
    // A `.git`-nested file, must be excluded by the VCS segment.
    touch(root, "scripts/.git/HEAD");

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert!(out.contains(&"lib/cvs-tools.txt".to_string()));
    assert!(
        !out.iter()
            .any(|p| p.starts_with("lib/CVS/")),
        "CVS/ subdirectory must be excluded at any depth: {out:?}",
    );
    assert!(
        !out.iter().any(|p| p.contains("/.git/")),
        ".git/ subdirectory must be excluded at any depth: {out:?}",
    );
}

#[test]
fn files_field_bare_basename_is_root_only() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "cli");
    touch(root, "bin/cli");
    touch(root, "lib/cli/index.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["cli"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["cli".to_string(), "package.json".into()]);
}

#[test]
fn files_field_overrides_root_gitignore() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    fs::write(root.join("pnpm"), "binary-content").unwrap();
    fs::write(root.join(".gitignore"), "pnpm\n").unwrap();

    let manifest = json!({
        "name": "@pnpm/linux-x64",
        "version": "11.12.0",
        "files": ["pnpm"],
    });
    let out = packlist(root, &manifest).unwrap();

    assert!(
        out.contains(&"pnpm".to_string()),
        r#"`files: ["pnpm"]` must override `.gitignore` that excludes `pnpm`; received {out:?}"#,
    );
}

#[test]
fn npmignore_disables_gitignore_in_same_directory() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "index.js");
    touch(root, "build/output.js");
    touch(root, "test/foo.test.js");
    fs::write(root.join(".gitignore"), "build/\n").unwrap();
    fs::write(root.join(".npmignore"), "test/\n").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert!(
        out.contains(&"build/output.js".to_string()),
        "`.npmignore` must supersede `.gitignore`; `build/` should be included: {out:?}",
    );
    assert!(
        !out.iter()
            .any(|p| p.starts_with("test/")),
        "`.npmignore` must exclude `test/`: {out:?}",
    );
}

#[test]
fn files_field_overrides_gitignore_with_npmignore_coexisting() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    fs::write(root.join("pnpm"), "binary-content").unwrap();
    touch(root, "nodes/extra");
    touch(root, "src/index.ts");
    fs::write(root.join(".gitignore"), "pnpm\n").unwrap();
    fs::write(root.join(".npmignore"), "nodes\n").unwrap();

    let manifest = json!({
        "name": "@pnpm/macos-arm64",
        "version": "11.12.0",
        "files": ["pnpm"],
    });
    let out = packlist(root, &manifest).unwrap();

    assert!(
        out.contains(&"pnpm".to_string()),
        "`files` must override both `.gitignore` and `.npmignore`; received {out:?}",
    );
    assert!(
        !out.contains(&"src/index.ts".to_string()),
        "files not in the `files` allowlist must be excluded: {out:?}",
    );
}

#[test]
fn files_field_entries_are_anchored_to_the_package_root() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "src/index.js");
    touch(root, "android/src/Main.java");
    touch(root, "example/src/App.tsx");
    touch(root, "example/android/app/src/main/AndroidManifest.xml");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["src", "android/src"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec!["android/src/Main.java".to_string(), "package.json".into(), "src/index.js".into(),],
    );
}

#[test]
fn files_field_keeps_explicitly_deep_patterns() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "lib/index.js");
    touch(root, "lib/__tests__/index.test.js");
    touch(root, "lib/nested/__tests__/deep.test.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["lib", "!**/__tests__"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["lib/index.js".to_string(), "package.json".into()]);
}

#[test]
fn files_field_exclusion_prunes_the_directory_it_names() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "src/a.js");
    touch(root, "test/fixture.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["**", "!**/test"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["package.json".to_string(), "src/a.js".into()]);
}

#[test]
fn files_field_exclusions_are_not_anchored() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "lib/index.js");
    touch(root, "lib/index.js.map");
    touch(root, "lib/nested/deep.js.map");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["lib", "!*.map"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["lib/index.js".to_string(), "package.json".into()]);
}

#[test]
fn files_field_named_file_survives_an_ancestor_exclusion() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "app.js");
    touch(root, "dist/app.js");
    touch(root, "dist/index.d.ts");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["**", "!dist", "dist/index.d.ts"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec!["app.js".to_string(), "dist/index.d.ts".into(), "package.json".into()],
        "an entry that names a file ships it even when another entry excludes its directory",
    );
}

#[test]
fn files_field_exclusion_naming_a_file_beats_a_later_glob() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "dist/index.js");
    touch(root, "dist/a.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["**", "!dist/index.js", "dist/**"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["dist/a.js".to_string(), "package.json".into()]);
}

#[test]
fn files_field_named_file_beats_a_later_glob_exclusion() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "lib/secret.js");
    touch(root, "lib/other.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["lib/secret.js", "!lib/*.js"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(out, vec!["lib/secret.js".to_string(), "package.json".into()]);
}

#[test]
fn files_field_named_file_follows_an_exclusion_that_names_it() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "lib/index.js");
    touch(root, "lib/secret.js");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["lib", "lib/secret.js", "!lib/secret.js"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec!["lib/index.js".to_string(), "package.json".into()],
        "an exclusion that names the file itself still wins over the entry naming it",
    );
}

#[test]
fn files_field_trailing_slash_entry_does_not_name_a_file() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "app.js");
    touch(root, "dist/app.js");
    touch(root, "dist/index.d.ts");

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["**", "!dist", "dist/index.d.ts/"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec!["app.js".to_string(), "package.json".into()],
        "a trailing slash makes the entry directory-only, so it re-adds nothing",
    );
}

#[cfg(unix)]
#[test]
fn includes_internal_symlinks_and_excludes_escaping_symlinks() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "real.txt");
    touch(root, "sub/nested.txt");

    let outside = tempdir().unwrap();
    touch(outside.path(), "secret.txt");

    std::os::unix::fs::symlink("real.txt", root.join("symlink-file.txt")).unwrap();
    std::os::unix::fs::symlink("sub", root.join("symlink-dir")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), root.join("symlink-outside"))
        .unwrap();
    let dir_name = root
        .file_name()
        .unwrap()
        .to_str()
        .unwrap();
    std::os::unix::fs::symlink(format!("../{dir_name}/real.txt"), root.join("symlink-reentering"))
        .unwrap();
    std::os::unix::fs::symlink(
        format!("../../{dir_name}/real.txt"),
        root.join("sub/nested-reentering"),
    )
    .unwrap();
    std::os::unix::fs::symlink("../real.txt", root.join("sub/nested-link")).unwrap();

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec![
            "package.json".to_string(),
            "real.txt".into(),
            "sub/nested-link".into(),
            "sub/nested.txt".into(),
            "symlink-dir".into(),
            "symlink-file.txt".into(),
        ],
    );
}

#[test]
fn npmignore_negation_reincludes_files_under_a_star_exclusion() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "index.js");
    touch(root, "lib/index.js");
    touch(root, "lib/utils/foo.js");
    fs::write(root.join(".npmignore"), "*\n!lib/**\n").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let out = packlist(root, &manifest).unwrap();

    assert_eq!(out, ["lib/index.js", "lib/utils/foo.js", "package.json"]);
}

#[test]
fn npmignore_honors_extglob_negations() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "index.js");
    touch(root, "settings.yaml");
    touch(root, "lib/index.js");
    touch(root, "lib/index.js.map");
    touch(root, "lib/.tsbuildinfo");
    touch(root, "lib/utils/foo.js");
    touch(root, "lib/utils/foo.js.map");
    touch(root, "src/a.ts");
    touch(root, "src/a.test.ts");
    touch(root, "test/a.js");
    fs::write(
        root.join(".npmignore"),
        "*\n!lib/**/!(*.js.map|.tsbuildinfo)\n!src/**/!(*.test.ts|*.test.tsx|*.snap|*.stories.*)\n!settings.yaml\n",
    )
    .unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0" });
    let out = packlist(root, &manifest).unwrap();

    assert_eq!(
        out,
        ["lib/index.js", "lib/utils/foo.js", "package.json", "settings.yaml", "src/a.ts"],
    );
}

fn nested_ignore_fixture(root: &std::path::Path) {
    touch(root, "package.json");
    touch(root, "src/index.js");
    touch(root, "src/index.test.js");
    touch(root, "src/util/format.js");
    touch(root, "src/util/format.test.js");
}

#[test]
fn files_field_keeps_subdirectory_npmignore() {
    for files in [json!(["src"]), json!(["src/**"])] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        nested_ignore_fixture(root);
        fs::write(root.join("src/.npmignore"), "*.test.js\n").unwrap();
        fs::write(root.join(".npmignore"), "src/index.js\n").unwrap();

        let manifest = json!({ "name": "x", "version": "0.0.0", "files": files });
        let mut out = packlist(root, &manifest).unwrap();
        out.sort();

        assert_eq!(
            out,
            vec!["package.json".to_string(), "src/index.js".into(), "src/util/format.js".into()],
            "files: {files}",
        );
    }
}

#[test]
fn files_field_keeps_subdirectory_gitignore_without_npmignore() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    nested_ignore_fixture(root);
    fs::write(root.join("src/util/.gitignore"), "*.test.js\n").unwrap();

    let manifest = json!({ "name": "x", "version": "0.0.0", "files": ["src"] });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec![
            "package.json".to_string(),
            "src/index.js".into(),
            "src/index.test.js".into(),
            "src/util/format.js".into(),
        ],
    );
}

#[test]
fn files_field_named_file_survives_a_subdirectory_ignore_file() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    nested_ignore_fixture(root);
    fs::write(root.join("src/.npmignore"), "*.test.js\nutil/\n").unwrap();

    let manifest = json!({
        "name": "x",
        "version": "0.0.0",
        "files": ["src", "src/index.test.js", "src/util/format.test.js"],
    });
    let mut out = packlist(root, &manifest).unwrap();
    out.sort();

    assert_eq!(
        out,
        vec![
            "package.json".to_string(),
            "src/index.js".into(),
            "src/index.test.js".into(),
            "src/util/format.test.js".into(),
        ],
    );
}

#[test]
fn files_field_supports_minimatch_extglobs() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for file in ["package.json", "lib/a.js", "lib/a.test.js", "a", "b", "foo", "foofoo"] {
        touch(root, file);
    }
    let manifest = json!({ "files": ["lib/!(*.test.js)", "@(a|b)", "+(foo)"] });
    assert_eq!(
        packlist(root, &manifest).unwrap(),
        ["a", "b", "foo", "foofoo", "lib/a.js", "package.json"],
    );
}

#[test]
fn required_paths_with_files_honor_nested_ignore_rules() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for file in ["package.json", "dist/index.js", "dist/other.js"] {
        touch(root, file);
    }
    fs::write(root.join("dist/.npmignore"), "index.js\n").unwrap();
    let manifest = json!({ "files": [], "main": "dist/index.js" });
    assert_eq!(packlist(root, &manifest).unwrap(), ["package.json"]);
}

#[test]
fn files_field_names_directory_symlink_below_excluded_ancestor() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    touch(root, "package.json");
    touch(root, "target/index.js");
    fs::create_dir(root.join("sub")).unwrap();
    pnpm_fs::symlink_dir(&root.join("target"), &root.join("sub/link")).unwrap();
    let outside = tempdir().unwrap();
    touch(outside.path(), "secret.js");
    pnpm_fs::symlink_dir(outside.path(), &root.join("sub/escape")).unwrap();
    let manifest = json!({ "files": ["**", "!sub", "sub/link", "sub/escape"] });
    assert_eq!(packlist(root, &manifest).unwrap(), ["package.json", "sub/link", "target/index.js"]);
}

#[test]
fn soft_exclusions_can_be_overridden_but_root_lockfiles_stay_excluded() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    for file in
        ["package.json", "file.orig", "npm-debug.log", ".DS_Store", "yarn.lock", "lib/yarn.lock"]
    {
        touch(root, file);
    }
    fs::write(root.join(".npmignore"), "!file.orig\n!npm-debug.log\n!.DS_Store\n!yarn.lock\n")
        .unwrap();
    let expected = [".DS_Store", "file.orig", "lib/yarn.lock", "npm-debug.log", "package.json"];
    assert_eq!(packlist(root, &json!({})).unwrap(), expected);
    let manifest = json!({ "files": ["file.orig", "npm-debug.log", ".DS_Store", "yarn.lock", "lib/yarn.lock"] });
    assert_eq!(packlist(root, &manifest).unwrap(), expected);
}
