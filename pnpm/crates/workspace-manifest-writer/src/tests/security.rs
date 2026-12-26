use super::{
    run_allow_builds,
    run_patched_deps,
    run_prune_unused_permissions,
};

#[cfg(unix)]
use crate::WORKSPACE_MANIFEST_FILENAME;
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use tempfile::TempDir;

#[cfg(unix)]
#[test]
fn set_allow_builds_replaces_a_symlinked_manifest_without_following_it() {
    use std::os::unix::fs::symlink;

    let dir = TempDir::new().expect("temp dir");
    // A file outside the manifest that a malicious symlink would target.
    let outside = dir.path().join("outside.txt");
    fs::write(&outside, "").expect("seed outside file");
    let manifest = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    symlink(&outside, &manifest).expect("symlink the manifest to the outside file");

    crate::set_allow_builds(dir.path(), [("esbuild", true)]).expect("update succeeds");

    // The atomic rename replaces the symlink's directory entry, so the
    // outside target is untouched and the manifest is now a regular file.
    assert_eq!(fs::read_to_string(&outside).expect("read outside"), "");
    assert!(
        !fs::symlink_metadata(&manifest)
            .expect("stat manifest")
            .file_type()
            .is_symlink(),
        "the manifest should no longer be a symlink",
    );
    assert_eq!(
        fs::read_to_string(&manifest).expect("read manifest"),
        "permissions:\n  esbuild:\n    build: true\n",
    );
}

#[test]
fn patched_dependency_removes_empty_or_null_block() {
    let empty = "packages:\n  - '*'\n\npatchedDependencies:\n\ncatalog:\n  react: 18.2.0\n";
    let out = run_patched_deps(Some(empty), &[]);
    assert_eq!(out, "packages:\n  - '*'\n\ncatalog:\n  react: 18.2.0\n");

    let null = "packages:\n  - '*'\n\npatchedDependencies: null\n\ncatalog:\n  react: 18.2.0\n";
    let out = run_patched_deps(Some(null), &[]);
    assert_eq!(out, "packages:\n  - '*'\n\ncatalog:\n  react: 18.2.0\n");
}

#[test]
fn upsert_patched_dependency_preserves_rules_and_metadata() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let manifest = dir.path().join("pnpm-workspace.yaml");
    std::fs::write(
        &manifest,
        concat!(
            "patchedDependencies:\n",
            "  unused: ignore\n",
            "  rules:\n",
            "    bar@1.0.0:\n",
            "      path: patches/bar.patch\n",
            "      unused: warn\n",
            "      fixes:\n",
            "        - GHSA-xxxx-yyyy-zzzz\n",
        ),
    )
    .expect("write manifest");

    crate::upsert_patched_dependency(dir.path(), "foo@1.0.0", "patches/foo@1.0.0.patch")
        .expect("upsert patched dependency");

    let updated = std::fs::read_to_string(&manifest).expect("read manifest");
    assert_eq!(
        updated,
        concat!(
            "patchedDependencies:\n",
            "  unused: ignore\n",
            "  rules:\n",
            "    bar@1.0.0:\n",
            "      path: patches/bar.patch\n",
            "      unused: warn\n",
            "      fixes:\n",
            "        - GHSA-xxxx-yyyy-zzzz\n",
            "    foo@1.0.0: patches/foo@1.0.0.patch\n",
        ),
    );
}

#[test]
fn upsert_patched_dependency_handles_unused_error_section() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let manifest = dir.path().join("pnpm-workspace.yaml");
    std::fs::write(
        &manifest,
        "patchedDependencies:\n  unused: error\n  rules:\n    bar@1.0.0: patches/bar.patch\n",
    )
    .expect("write manifest");

    crate::upsert_patched_dependency(dir.path(), "foo@1.0.0", "patches/foo.patch").expect("upsert");

    let updated = std::fs::read_to_string(&manifest).expect("read manifest");
    assert_eq!(
        updated,
        concat!(
            "patchedDependencies:\n",
            "  unused: error\n",
            "  rules:\n",
            "    bar@1.0.0: patches/bar.patch\n",
            "    foo@1.0.0: patches/foo.patch\n",
        ),
    );
}

#[test]
fn commit_patched_dependency_clears_fixes() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let manifest = dir.path().join("pnpm-workspace.yaml");
    std::fs::write(
        &manifest,
        concat!(
            "patchedDependencies:\n",
            "  bar@1.0.0:\n",
            "    path: patches/bar.patch\n",
            "    unused: warn\n",
            "    fixes:\n",
            "      - GHSA-xxxx-yyyy-zzzz\n",
        ),
    )
    .expect("write manifest");

    crate::commit_patched_dependency(
        dir.path(),
        "bar@1.0.0",
        "patches/bar-new.patch",
        crate::PatchFixClaimMode::Clear,
    )
    .expect("commit bar");

    let updated = std::fs::read_to_string(&manifest).expect("read manifest");
    assert_eq!(
        updated,
        concat!(
            "patchedDependencies:\n",
            "  bar@1.0.0:\n",
            "    path: patches/bar-new.patch\n",
            "    unused: warn\n",
        ),
    );
}

#[test]
fn commit_patched_dependency_rejects_multiline_flow_entry() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let manifest = dir.path().join("pnpm-workspace.yaml");
    let original = "patchedDependencies:\n  baz@1.0.0: {\n    path: patches/baz.patch,\n  }\n";
    std::fs::write(&manifest, original).expect("write manifest");

    let err = crate::commit_patched_dependency(
        dir.path(),
        "baz@1.0.0",
        "patches/baz-new.patch",
        crate::PatchFixClaimMode::Clear,
    )
    .expect_err("multiline flow entry should be rejected");
    assert!(matches!(err, crate::UpdateWorkspaceManifestError::UnsupportedInlineBlock { .. }));
    assert_eq!(std::fs::read_to_string(&manifest).expect("read manifest"), original);
}

#[test]
fn commit_patched_dependency_updates_existing_scalar_entry() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let manifest = dir.path().join("pnpm-workspace.yaml");
    std::fs::write(&manifest, "patchedDependencies:\n  foo@1.0.0: patches/foo.patch\n")
        .expect("write manifest");

    crate::commit_patched_dependency(
        dir.path(),
        "foo@1.0.0",
        "patches/foo@1.0.0.patch",
        crate::PatchFixClaimMode::Clear,
    )
    .expect("commit scalar");

    assert_eq!(
        std::fs::read_to_string(&manifest).expect("read manifest"),
        "patchedDependencies:\n  foo@1.0.0: patches/foo@1.0.0.patch\n",
    );
}

#[test]
fn set_patched_dependencies_preserves_multiline_flow_detailed_entry() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let manifest = dir.path().join("pnpm-workspace.yaml");
    std::fs::write(
        &manifest,
        concat!(
            "patchedDependencies:\n",
            "  bar@1.0.0: {\n",
            "    path: patches/bar.patch,\n",
            "    unused: warn,\n",
            "    fixes: [GHSA-xxxx-yyyy-zzzz],\n",
            "  }\n",
            "  foo@1.0.0: patches/foo.patch\n",
        ),
    )
    .expect("write manifest");

    let retained =
        indexmap::IndexMap::from([("bar@1.0.0".to_string(), "patches/bar.patch".to_string())]);
    crate::set_patched_dependencies(dir.path(), &retained).expect("set patched dependencies");

    assert_eq!(
        std::fs::read_to_string(&manifest).expect("read manifest"),
        concat!(
            "patchedDependencies:\n",
            "  bar@1.0.0: {\n",
            "    path: patches/bar.patch,\n",
            "    unused: warn,\n",
            "    fixes: [GHSA-xxxx-yyyy-zzzz],\n",
            "  }\n",
        ),
    );
}

#[test]
fn set_patched_dependencies_removes_omitted_detailed_entry() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let manifest = dir.path().join("pnpm-workspace.yaml");
    std::fs::write(
        &manifest,
        concat!(
            "packages:\n",
            "  - '*'\n\n",
            "patchedDependencies:\n",
            "  bar@1.0.0:\n",
            "    path: patches/bar.patch\n",
            "    unused: warn\n",
        ),
    )
    .expect("write manifest");

    crate::set_patched_dependencies(dir.path(), &indexmap::IndexMap::new())
        .expect("set patched dependencies");

    let updated = std::fs::read_to_string(&manifest).expect("read manifest");
    assert_eq!(updated, "packages:\n  - '*'\n");
}

/// An escaped quote does not end a double-quoted scalar, so a `#` after
/// it is still inside the value.
#[test]
fn allow_builds_replaces_a_value_with_an_escaped_quote() {
    let out = run_allow_builds(
        Some("allowBuilds:\n  esbuild: \"a \\\" # b\" # real\n"),
        &[("esbuild", false)],
    );
    assert_eq!(out.as_deref(), Some("permissions:\n  esbuild:\n    build: false\n"));
}

#[test]
fn prune_allow_builds_prunes_an_escaped_quoted_key() {
    let original = "allowBuilds:\n  \"\\u0066oo\": set this to true or false\n  bar: true\n";
    let out = run_prune_unused_permissions(Some(original), &["bar"]);
    assert_eq!(out.as_deref(), Some("allowBuilds:\n  bar: true\n"));
}
