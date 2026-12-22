use super::{
    PatchFileRemoval,
    PatchFileRemovalError,
    PatchRemovalContext,
    PatchRemovalTarget,
    PatchRemoveFs,
    join_setting_path,
    remove_empty_patch_dirs,
    remove_empty_patch_dirs_with_fs,
    unlink_patch_if_exists,
};
use indexmap::IndexMap;
use std::path::Path;

#[cfg(unix)]
#[test]
fn a_file_stays_when_a_kept_entry_names_it_through_a_symlink() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let patches = tmp.path().join("patches");
    std::fs::create_dir_all(&patches).expect("create patches dir");
    std::fs::write(patches.join("through-dir.patch"), "patch").expect("write patch");
    std::fs::write(patches.join("through-file.patch"), "patch").expect("write patch");
    std::fs::write(patches.join("unshared.patch"), "patch").expect("write patch");
    std::os::unix::fs::symlink(&patches, tmp.path().join("patch-alias")).expect("symlink dir");
    std::os::unix::fs::symlink("through-file.patch", patches.join("middle-link.patch"))
        .expect("symlink file");
    std::os::unix::fs::symlink(patches.join("middle-link.patch"), patches.join("link.patch"))
        .expect("symlink a symlink");
    std::fs::create_dir_all(patches.join("sub/deep")).expect("create nested dir");
    std::fs::write(patches.join("sub/through-dotdot.patch"), "patch").expect("write patch");
    std::os::unix::fs::symlink(patches.join("sub/deep"), patches.join("deep-link"))
        .expect("symlink nested dir");
    let patched_dependencies = IndexMap::from(
        [
            ("removed-a@1.0.0", "patches/through-dir.patch"),
            ("removed-b@1.0.0", "patches/through-file.patch"),
            ("removed-c@1.0.0", "patches/unshared.patch"),
            ("removed-d@1.0.0", "patches/sub/through-dotdot.patch"),
            ("removed-e@1.0.0", "patches/middle-link.patch"),
            ("kept-a@1.0.0", "patch-alias/through-dir.patch"),
            ("kept-b@1.0.0", "patches/link.patch"),
            ("kept-c@1.0.0", "patches/deep-link/../through-dotdot.patch"),
        ]
        .map(|(patch, patch_file)| (patch.to_string(), patch_file.to_string())),
    );
    let removed = [
        "removed-a@1.0.0",
        "removed-b@1.0.0",
        "removed-c@1.0.0",
        "removed-d@1.0.0",
        "removed-e@1.0.0",
    ]
    .map(str::to_string);

    PatchFileRemoval::plan(tmp.path(), "patches", &patched_dependencies, &removed)
        .expect("plan")
        .run()
        .expect("remove patch files");

    assert!(patches.join("through-dir.patch").exists());
    assert!(patches.join("through-file.patch").exists());
    assert!(patches.join("middle-link.patch").is_symlink());
    assert!(patches.join("sub/through-dotdot.patch").exists());
    assert!(!patches.join("unshared.patch").exists());
}

#[cfg(unix)]
#[test]
fn the_longest_symlink_chain_the_system_follows_keeps_its_file() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let patches = tmp.path().join("patches");
    std::fs::create_dir_all(&patches).expect("create patches dir");
    std::fs::write(patches.join("link-0.patch"), "patch").expect("write patch");
    for link in 1..=40 {
        std::os::unix::fs::symlink(
            format!("link-{}.patch", link - 1),
            patches.join(format!("link-{link}.patch")),
        )
        .expect("symlink the previous link");
    }
    let patched_dependencies = IndexMap::from(
        [("removed@1.0.0", "patches/link-0.patch"), ("kept@1.0.0", "patches/link-40.patch")].map(
            |(patch, patch_file)| (patch.to_string(), patch_file.to_string()),
        ),
    );

    PatchFileRemoval::plan(tmp.path(), "patches", &patched_dependencies, &["removed@1.0.0".into()])
        .expect("plan")
        .run()
        .expect("remove patch files");

    assert!(patches.join("link-0.patch").exists());
}

#[cfg(unix)]
#[test]
fn a_symlinked_patch_dir_stays_when_its_last_patch_is_removed() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let patches = tmp.path().join("patches");
    std::fs::create_dir_all(patches.join("real")).expect("create patches dir");
    std::fs::write(patches.join("real/pkg.patch"), "patch").expect("write patch");
    std::os::unix::fs::symlink(patches.join("real"), patches.join("alias")).expect("symlink dir");
    let patched_dependencies =
        IndexMap::from([("removed@1.0.0".to_string(), "patches/alias/pkg.patch".to_string())]);

    PatchFileRemoval::plan(tmp.path(), "patches", &patched_dependencies, &["removed@1.0.0".into()])
        .expect("plan")
        .run()
        .expect("remove patch files");

    assert!(!patches.join("real/pkg.patch").exists());
    assert!(patches.join("alias").is_symlink());
}

#[test]
fn a_file_named_by_keeping_stays() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let patches = tmp.path().join("patches");
    std::fs::create_dir_all(&patches).expect("create patches dir");
    std::fs::write(patches.join("shared.patch"), "patch").expect("write patch");
    let patched_dependencies =
        IndexMap::from([("removed@1.0.0".to_string(), "patches/shared.patch".to_string())]);

    PatchFileRemoval::plan(tmp.path(), "patches", &patched_dependencies, &["removed@1.0.0".into()])
        .expect("plan")
        .keeping([patches.join("shared.patch")])
        .run()
        .expect("remove patch files");

    assert!(patches.join("shared.patch").exists());
}

#[test]
fn an_entry_that_stays_is_not_checked_and_keeps_the_file_it_shares() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let patches = tmp.path().join("patches");
    std::fs::create_dir_all(&patches).expect("create patches dir");
    std::fs::write(patches.join("shared.patch"), "shared").expect("write shared patch");
    std::fs::write(patches.join("removed.patch"), "removed").expect("write removed patch");
    let patched_dependencies = IndexMap::from([
        ("removed@1.0.0".to_string(), "patches/removed.patch".to_string()),
        ("removed-sharing@1.0.0".to_string(), "patches/shared.patch".to_string()),
        ("kept-sharing@1.0.0".to_string(), "./patches/shared.patch".to_string()),
        ("kept-outside@1.0.0".to_string(), "../outside.patch".to_string()),
    ]);
    let removed = ["removed@1.0.0".to_string(), "removed-sharing@1.0.0".to_string()];

    PatchFileRemoval::plan(tmp.path(), "patches", &patched_dependencies, &removed)
        .expect("an entry that stays does not have to be inside patchesDir")
        .run()
        .expect("remove patch files");

    assert!(!patches.join("removed.patch").exists());
    assert!(patches.join("shared.patch").exists());
}

#[test]
fn patch_removal_context_rejects_patches_dir_outside_project() {
    let tmp = tempfile::tempdir().expect("temp dir");

    let Err(err) = PatchRemovalContext::new(tmp.path(), "../patches") else {
        panic!("outside patches dir should error");
    };

    assert!(matches!(err, PatchFileRemovalError::PatchesDirOutsideProject { .. }));
}

#[cfg(unix)]
#[test]
fn patch_removal_context_rejects_real_patches_dir_symlink_outside_project() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let project = tmp.path().join("project");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&project).expect("create project");
    std::fs::create_dir_all(&outside).expect("create outside");
    std::os::unix::fs::symlink(&outside, project.join("patches")).expect("symlink patches dir");

    let Err(err) = PatchRemovalContext::new(&project, "patches") else {
        panic!("symlinked outside patches dir should error");
    };

    assert!(matches!(err, PatchFileRemovalError::PatchesDirOutsideProject { .. }));
}

#[test]
fn patch_removal_target_rejects_patch_file_outside_patches_dir() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let ctx = PatchRemovalContext::new(tmp.path(), "patches").expect("context");

    let Err(err) = PatchRemovalTarget::new("other/pkg.patch", &ctx) else {
        panic!("patch file outside patches dir should error");
    };

    assert!(matches!(err, PatchFileRemovalError::PatchFileOutsidePatchesDir { .. }));
}

#[test]
fn patch_removal_target_rejects_directory_entries() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let patches = tmp.path().join("patches");
    std::fs::create_dir_all(patches.join("pkg.patch")).expect("create directory patch target");
    let ctx = PatchRemovalContext::new(tmp.path(), "patches").expect("context");

    let Err(err) = PatchRemovalTarget::new("patches/pkg.patch", &ctx) else {
        panic!("directory patch target should error");
    };

    assert!(matches!(err, PatchFileRemovalError::PatchFileIsDirectory { .. }));
}

#[cfg(unix)]
#[test]
fn patch_removal_target_reports_lstat_errors() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let patches = tmp.path().join("patches");
    std::fs::create_dir_all(&patches).expect("create patches dir");
    std::fs::write(patches.join("not-a-dir"), "file").expect("write file parent");
    let ctx = PatchRemovalContext::new(tmp.path(), "patches").expect("context");

    let Err(err) = PatchRemovalTarget::new("patches/not-a-dir/pkg.patch", &ctx) else {
        panic!("non-directory parent should error");
    };

    assert!(matches!(err, PatchFileRemovalError::ReadPatchDir { .. }));
}

#[test]
fn join_setting_path_ignores_root_and_current_dir_components() {
    let tmp = tempfile::tempdir().expect("temp dir");

    assert_eq!(
        join_setting_path(tmp.path().to_path_buf(), "./patches/./nested"),
        tmp.path()
            .join("patches")
            .join("nested"),
    );

    #[cfg(unix)]
    assert_eq!(join_setting_path(tmp.path().to_path_buf(), "/patches"), tmp.path().join("patches"));
}

#[test]
fn unlink_patch_if_exists_ignores_missing_existing_target() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let target = PatchRemovalTarget {
        parent_dir: tmp.path().join("patches"),
        target_path: tmp.path().join("patches/pkg.patch"),
        target_exists: true,
    };

    unlink_patch_if_exists(&target).expect("missing target is ignored");
}

#[test]
fn unlink_patch_if_exists_reports_remove_errors() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let target_path = tmp.path().join("patches/pkg.patch");
    std::fs::create_dir_all(&target_path).expect("create directory at target path");
    let target = PatchRemovalTarget {
        parent_dir: tmp.path().join("patches"),
        target_path,
        target_exists: true,
    };

    let err = unlink_patch_if_exists(&target).expect_err("directory target should fail to unlink");

    assert!(matches!(err, PatchFileRemovalError::RemovePatchFile { .. }));
}

#[test]
fn remove_empty_patch_dirs_removes_empty_dirs_and_ignores_missing_dirs() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let empty = tmp
        .path()
        .join("patches")
        .join("nested");
    std::fs::create_dir_all(&empty).expect("create empty patch dir");
    let missing = tmp
        .path()
        .join("patches")
        .join("missing");

    remove_empty_patch_dirs(&[
        PatchRemovalTarget {
            parent_dir: empty.clone(),
            target_path: empty.join("pkg.patch"),
            target_exists: false,
        },
        PatchRemovalTarget {
            parent_dir: missing,
            target_path: tmp.path().join("patches/missing/pkg.patch"),
            target_exists: false,
        },
    ])
    .expect("remove empty dirs");

    assert!(!empty.exists(), "empty patch dir should be removed");
}

#[test]
fn remove_empty_patch_dirs_reports_read_errors() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let parent = tmp.path().join("patches");
    std::fs::write(&parent, "not a directory").expect("write file parent");

    let err = remove_empty_patch_dirs(&[PatchRemovalTarget {
        parent_dir: parent,
        target_path: tmp.path().join("patches/pkg.patch"),
        target_exists: false,
    }])
    .expect_err("file parent should error");

    assert!(matches!(err, PatchFileRemovalError::ReadPatchDir { .. }));
}

#[test]
fn remove_empty_patch_dirs_reports_remove_errors() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let empty = tmp
        .path()
        .join("patches")
        .join("nested");

    let result = remove_empty_patch_dirs_with_fs(
        &[PatchRemovalTarget {
            parent_dir: empty.clone(),
            target_path: empty.join("pkg.patch"),
            target_exists: false,
        }],
        &RemoveDirErrorFs,
    );

    assert!(matches!(result, Err(PatchFileRemovalError::RemovePatchDir { .. })));
}

#[test]
fn remove_empty_patch_dirs_keeps_non_empty_dirs() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let parent = tmp
        .path()
        .join("patches")
        .join("nested");

    remove_empty_patch_dirs_with_fs(
        &[PatchRemovalTarget {
            parent_dir: parent.clone(),
            target_path: parent.join("pkg.patch"),
            target_exists: false,
        }],
        &NonEmptyDirFs,
    )
    .expect("keep non-empty dir");
}

struct RemoveDirErrorFs;

impl PatchRemoveFs for RemoveDirErrorFs {
    fn is_dir_empty(&self, _path: &Path) -> std::io::Result<bool> {
        Ok(true)
    }

    fn remove_dir(&self, _path: &Path) -> std::io::Result<()> {
        Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "blocked remove_dir"))
    }
}

struct NonEmptyDirFs;

impl PatchRemoveFs for NonEmptyDirFs {
    fn is_dir_empty(&self, _path: &Path) -> std::io::Result<bool> {
        Ok(false)
    }

    fn remove_dir(&self, _path: &Path) -> std::io::Result<()> {
        panic!("non-empty dirs should not be removed")
    }
}
