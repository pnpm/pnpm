use super::{
    AddFilesFromDirError,
    BundledPackageDirs,
    add_files_from_dir,
    add_files_from_dir_with_bundled,
    collect_pending_entries,
    ingest::{
        PARALLEL_INGEST_THRESHOLD,
        STREAM_FILE_THRESHOLD,
        ingest_parallel,
        ingest_serial,
    },
};
#[cfg(unix)]
use crate::SYMLINK_MODE;
use crate::{
    CafsFileInfo,
    HASH_ALGORITHM,
    PackageFilesIndex,
    StoreDir,
    StoreIndex,
    StoreIndexWriter,
    upload_with_diff,
};
use pretty_assertions::assert_eq;
#[cfg(unix)]
use std::os::unix::fs::{
    self as unix_fs,
    PermissionsExt,
};
use std::{
    collections::{
        BTreeMap,
        BTreeSet,
        HashMap,
    },
    fs,
    path::Path,
};
use tempfile::tempdir;

fn make_store() -> (tempfile::TempDir, StoreDir) {
    let tmp = tempdir().expect("create temp dir");
    let store_dir = StoreDir::from(tmp.path().to_path_buf());
    store_dir.init().expect("init store dir");
    (tmp, store_dir)
}

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dir");
    }
    fs::write(path, contents).expect("write file");
}

#[cfg(unix)]
fn symlink_dir(target: &Path, link: &Path) {
    unix_fs::symlink(target, link).expect("create directory symlink");
}

#[cfg(windows)]
fn symlink_dir(target: &Path, link: &Path) {
    junction::create(target, link).expect("create directory junction");
}

#[test]
fn captures_top_level_files() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    write(&pkg_dir.path().join("index.js"), "console.log('hi')\n");
    write(&pkg_dir.path().join("package.json"), "{\"name\":\"x\"}\n");

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    let keys: Vec<_> = added.files.keys().cloned().collect();
    let mut keys = keys;
    keys.sort();
    assert_eq!(keys, vec!["index.js".to_string(), "package.json".to_string()]);

    let pkg = added.files.get("package.json").unwrap();
    assert_eq!(pkg.size, b"{\"name\":\"x\"}\n".len() as u64);
}

/// Forward-slash relative paths are required so the resulting
/// `FilesIndex` round-trips through pnpm without renormalisation.
#[test]
fn nested_paths_use_forward_slashes() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    write(&pkg_dir.path().join("lib/inner/deep.js"), "deep\n");

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    assert!(added.files.contains_key("lib/inner/deep.js"), "got keys: {:?}", added.files.keys());
}

#[cfg(unix)]
#[test]
fn executable_files_get_exec_suffix() {
    use std::os::unix::fs::PermissionsExt;
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    let bin = pkg_dir.path().join("bin/run");
    write(&bin, "#!/bin/sh\necho hi\n");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("chmod");

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    let info = added.files.get("bin/run").expect("entry for bin/run");
    assert_eq!(info.mode & 0o111, 0o111);

    let on_disk = store_dir.cas_file_path_by_mode(&info.digest, info.mode).unwrap();
    let path_str = on_disk.to_string_lossy();
    assert!(path_str.ends_with("-exec"), "expected -exec suffix, got `{path_str}`");
}

#[test]
fn top_level_node_modules_is_skipped() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    write(&pkg_dir.path().join("index.js"), "x\n");
    write(&pkg_dir.path().join("node_modules/dep/index.js"), "y\n");

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    let keys: Vec<_> = added.files.keys().cloned().collect();
    assert_eq!(keys, vec!["index.js".to_string()]);
}

#[test]
fn bundled_package_directories_are_walked_without_other_top_level_node_modules() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    for path in [
        "node_modules/abbrev/package.json",
        "node_modules/abbrev/lib/new.js",
        "node_modules/@scope/bundled/index.js",
        "node_modules/@scope/other/index.js",
        "node_modules/other/index.js",
        "node_modules/.bin/abbrev",
        "index.js",
    ] {
        write(&pkg_dir.path().join(path), "content\n");
    }
    let bundled = BundledPackageDirs::from_files([
        "index.js",
        "node_modules/abbrev/package.json",
        "node_modules/@scope/bundled/index.js",
    ]);

    let added = add_files_from_dir_with_bundled(&store_dir, pkg_dir.path(), bundled).expect("walk");

    let mut keys: Vec<_> = added.files.into_keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        vec![
            "index.js",
            "node_modules/@scope/bundled/index.js",
            "node_modules/abbrev/lib/new.js",
            "node_modules/abbrev/package.json",
        ],
    );
}

#[test]
fn files_outside_node_modules_name_no_bundled_package() {
    assert!(BundledPackageDirs::from_files(["index.js", "lib/node_modules/x/a.js"]).is_none());
}

#[test]
fn top_level_node_modules_link_is_not_reported_as_build_output() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    write(&pkg_dir.path().join("index.js"), "x\n");
    let dependency_dir = tempdir().expect("create dependency dir");
    write(&dependency_dir.path().join("index.js"), "dependency\n");
    symlink_dir(dependency_dir.path(), &pkg_dir.path().join("node_modules"));

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    assert!(!added.has_unrecorded_symlinks);
    assert!(
        !added.files
            .keys()
            .any(|path| path.starts_with("node_modules/")),
    );
}

#[test]
fn nested_node_modules_is_walked() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    write(&pkg_dir.path().join("lib/node_modules/inner.js"), "i\n");

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    assert!(
        added.files.contains_key("lib/node_modules/inner.js"),
        "got keys: {:?}",
        added.files.keys(),
    );
}

#[cfg(unix)]
#[test]
fn symlinks_pointing_outside_root_are_skipped() {
    let (_tmp, store_dir) = make_store();
    let outside = tempdir().expect("create outside dir");
    write(&outside.path().join("secret"), "leaked\n");

    let pkg_dir = tempdir().expect("create pkg dir");
    write(&pkg_dir.path().join("index.js"), "x\n");
    unix_fs::symlink(outside.path().join("secret"), pkg_dir.path().join("leak"))
        .expect("create symlink");

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    let mut keys: Vec<_> = added.files.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, vec!["index.js".to_string()]);
}

#[cfg(unix)]
#[test]
fn relative_symlinks_within_root_are_recorded() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    write(&pkg_dir.path().join("target.js"), "ok\n");
    write(&pkg_dir.path().join("lib/index.js"), "lib\n");
    unix_fs::symlink("target.js", pkg_dir.path().join("alias.js")).expect("create symlink");
    unix_fs::symlink("lib", pkg_dir.path().join("lib-link")).expect("create dir symlink");

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    assert!(!added.has_unrecorded_symlinks);
    let mut keys: Vec<&String> = added.files.keys().collect();
    keys.sort();
    assert_eq!(keys, ["alias.js", "lib-link", "lib/index.js", "target.js"]);
    for (link, target) in [("alias.js", "target.js"), ("lib-link", "lib")] {
        let info = &added.files[link];
        assert_eq!(info.mode, SYMLINK_MODE);
        let cas_path =
            store_dir.cas_file_path_by_mode(&info.digest, info.mode).expect("symlink CAFS path");
        assert_eq!(fs::read_to_string(cas_path).expect("read symlink target"), target);
    }
}

#[cfg(unix)]
#[test]
fn unrecordable_symlinks_within_root_are_followed() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    write(&pkg_dir.path().join("target.js"), "ok\n");
    unix_fs::symlink(pkg_dir.path().join("target.js"), pkg_dir.path().join("alias.js"))
        .expect("create absolute symlink");

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    assert!(added.has_unrecorded_symlinks);
    let info_target = added.files.get("target.js").expect("target.js");
    let info_alias = added.files.get("alias.js").expect("alias.js");
    assert_eq!(
        info_target.digest, info_alias.digest,
        "alias must hash to the same digest as its target",
    );
}

/// A directory symlink that loops back to a parent must not infinite-
/// recurse. The `visited` set carrying canonical paths is the defense.
#[cfg(unix)]
#[test]
fn directory_cycle_terminates() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    let sub = pkg_dir.path().join("sub");
    fs::create_dir_all(&sub).expect("mkdir sub");
    write(&sub.join("file.txt"), "f\n");
    unix_fs::symlink("..", sub.join("up")).expect("create dir symlink loop");

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    // Must contain sub/file.txt; absence would be a bug, infinite
    // recursion would have hung this test.
    assert!(added.files.contains_key("sub/file.txt"), "got keys: {:?}", added.files.keys());
}

/// Walking a missing root surfaces a structured error rather than
/// silently returning an empty map. Use a tempdir subpath so the
/// "missing" assertion works on every platform (Windows would not
/// guarantee `/this/does/not/exist/anywhere` is missing).
#[test]
fn missing_root_errors() {
    let (_tmp, store_dir) = make_store();
    let parent = tempdir().expect("create tempdir");
    let missing = parent.path().join("does-not-exist");
    let err = add_files_from_dir(&store_dir, &missing);
    assert!(matches!(err, Err(AddFilesFromDirError::CanonicalizeRoot { .. })));
}

fn sorted_files(files: HashMap<String, CafsFileInfo>) -> BTreeMap<String, CafsFileInfo> {
    files.into_iter().collect()
}

fn assert_cas_blobs_exist(store_dir: &StoreDir, files: &BTreeMap<String, CafsFileInfo>) {
    for (rel, info) in files {
        let cas_path = store_dir
            .cas_file_path_by_mode(&info.digest, info.mode)
            .unwrap_or_else(|| panic!("valid CAS path for {rel}"));
        assert!(cas_path.is_file(), "missing CAS blob for {rel} at {}", cas_path.display());
    }
}

fn populate_large_mixed_tree(pkg_dir: &Path, count: usize) {
    for index in 0..count {
        let bucket = index % 10;
        let payload = if index % 7 == 0 {
            String::new()
        } else if index % 5 == 0 {
            "shared-content-across-multiple-entries\n".to_string()
        } else {
            format!("file-{index}-payload-{}\n", index * 31)
        };
        let rel = format!("src/mod_{bucket}/file_{index}.js");
        write(&pkg_dir.join(rel), &payload);
    }
    write(&pkg_dir.join("node_modules/bundled/index.js"), "bundled-ok\n");
    write(&pkg_dir.join("node_modules/unbundled/index.js"), "ignored\n");
}

#[cfg(unix)]
fn add_unix_mixed_entries(pkg_dir: &Path, outside: &Path) {
    let bin = pkg_dir.join("bin/tool");
    write(&bin, "#!/bin/sh\necho ok\n");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).expect("chmod exec");
    unix_fs::symlink("../src/mod_0/file_0.js", pkg_dir.join("bin/link.js"))
        .expect("create relative symlink");
    unix_fs::symlink("src/mod_1", pkg_dir.join("mod1-link")).expect("create dir symlink");
    unix_fs::symlink(pkg_dir.join("src/mod_2/file_2.js"), pkg_dir.join("abs-link.js"))
        .expect("create absolute inside symlink");
    write(&outside.join("secret.txt"), "outside\n");
    unix_fs::symlink(outside.join("secret.txt"), pkg_dir.join("leak.txt"))
        .expect("create outside symlink");
}

#[test]
fn parallel_matches_serial_across_mixed_tree() {
    let pkg_dir = tempdir().expect("create pkg dir");
    let outside = tempdir().expect("create outside dir");
    let _ = &outside;
    populate_large_mixed_tree(pkg_dir.path(), 400);
    #[cfg(unix)]
    add_unix_mixed_entries(pkg_dir.path(), outside.path());

    let bundled = BundledPackageDirs::from_files(["node_modules/bundled/index.js"]);
    let collected = collect_pending_entries(pkg_dir.path(), bundled).expect("collect pending");
    assert!(collected.pending.len() >= PARALLEL_INGEST_THRESHOLD);
    let ordered_paths: Vec<&str> = collected.pending
        .iter()
        .map(|entry| entry.relative_subpath.as_str())
        .collect();
    let mut sorted_paths = ordered_paths.clone();
    sorted_paths.sort_unstable();
    assert_eq!(ordered_paths, sorted_paths);

    let (_tmp_serial, store_serial) = make_store();
    let (_tmp_parallel, store_parallel) = make_store();
    let serial_files =
        sorted_files(ingest_serial(&store_serial, &collected).expect("serial ingest"));
    let parallel_files =
        sorted_files(ingest_parallel(&store_parallel, &collected).expect("parallel ingest"));
    assert_eq!(parallel_files, serial_files);
    assert_cas_blobs_exist(&store_parallel, &parallel_files);

    let (_tmp_e2e, store_e2e) = make_store();
    let e2e = add_files_from_dir_with_bundled(
        &store_e2e,
        pkg_dir.path(),
        BundledPackageDirs::from_files(["node_modules/bundled/index.js"]),
    )
    .expect("e2e walk");
    assert_eq!(e2e.has_unrecorded_symlinks, collected.has_unrecorded_symlinks);
    assert_eq!(sorted_files(e2e.files), parallel_files);
    #[cfg(unix)]
    {
        assert!(collected.has_unrecorded_symlinks);
        assert_eq!(parallel_files["bin/link.js"].mode, SYMLINK_MODE);
        assert_eq!(parallel_files["mod1-link"].mode, SYMLINK_MODE);
        assert_eq!(parallel_files["bin/tool"].mode & 0o111, 0o111);
        assert_eq!(
            parallel_files["abs-link.js"].digest,
            parallel_files["src/mod_2/file_2.js"].digest,
        );
        assert!(!parallel_files.contains_key("leak.txt"));
    }
    assert!(parallel_files.contains_key("node_modules/bundled/index.js"));
    assert!(!parallel_files.contains_key("node_modules/unbundled/index.js"));
}

#[test]
fn threshold_boundary_and_hundreds_of_files() {
    for count in [PARALLEL_INGEST_THRESHOLD - 1, PARALLEL_INGEST_THRESHOLD, 500] {
        let (_tmp, store_dir) = make_store();
        let pkg_dir = tempdir().expect("create pkg dir");
        for index in 0..count {
            write(
                &pkg_dir
                    .path()
                    .join(format!("dir_{}/item_{index}.txt", index % 8)),
                &format!("v{index}"),
            );
        }
        let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
        assert_eq!(added.files.len(), count);
        let sorted = sorted_files(added.files);
        assert_cas_blobs_exist(&store_dir, &sorted);
    }
}

#[test]
fn parallel_streams_large_file_matching_buffered_cas() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    for index in 0..PARALLEL_INGEST_THRESHOLD {
        write(
            &pkg_dir
                .path()
                .join(format!("small_{index}.txt")),
            &format!("s{index}"),
        );
    }
    let large_len = usize::try_from(STREAM_FILE_THRESHOLD).expect("threshold fits usize") + 1024;
    let large_payload = vec![b'x'; large_len];
    let large_path = pkg_dir.path().join("large.bin");
    fs::write(&large_path, &large_payload).expect("write large file");
    #[cfg(unix)]
    fs::set_permissions(&large_path, fs::Permissions::from_mode(0o644)).expect("chmod 0o644");

    #[cfg(unix)]
    let large_exec_payload = vec![b'y'; large_len];
    #[cfg(unix)]
    {
        let exec_path = pkg_dir.path().join("large.sh");
        fs::write(&exec_path, &large_exec_payload).expect("write large exec file");
        fs::set_permissions(&exec_path, fs::Permissions::from_mode(0o755)).expect("chmod 0o755");
    }

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("walk");
    let entry = &added.files["large.bin"];
    let cas_path = store_dir
        .cas_file_path_by_mode(&entry.digest, entry.mode)
        .expect("valid large.bin CAS path");
    assert_eq!(fs::read(&cas_path).expect("read streamed blob"), large_payload);

    let expected_mode =
        pnpm_fs::file_mode::file_mode_of(&fs::metadata(&large_path).expect("stat large.bin"))
            .mode();
    let (_ref_tmp, ref_store) = make_store();
    let expected = ref_store
        .write_cas_file(&large_payload, false)
        .expect("write reference blob")
        .index_entry(expected_mode, None);
    assert_eq!(*entry, expected);

    #[cfg(unix)]
    {
        let exec_entry = &added.files["large.sh"];
        let exec_cas_path = store_dir
            .cas_file_path_by_mode(&exec_entry.digest, exec_entry.mode)
            .expect("valid large.sh CAS path");
        assert!(exec_cas_path.to_string_lossy().ends_with("-exec"));
        assert_eq!(fs::read(&exec_cas_path).expect("read streamed exec blob"), large_exec_payload);
        let expected_exec_mode = pnpm_fs::file_mode::file_mode_of(
            &fs::metadata(pkg_dir.path().join("large.sh")).expect("stat large.sh"),
        )
        .mode();
        let expected_exec = ref_store
            .write_cas_file(&large_exec_payload, true)
            .expect("write reference exec blob")
            .index_entry(expected_exec_mode, None);
        assert_eq!(*exec_entry, expected_exec);
    }
}

#[tokio::test]
async fn parallel_upload_with_diff_reuses_cached_entries() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    for index in 0..200 {
        write(
            &pkg_dir
                .path()
                .join(format!("lib/f_{index}.js")),
            &format!("content-{index}\n"),
        );
    }

    let base_added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("base hash");
    let base_index = PackageFilesIndex {
        manifest: None,
        requires_build: Some(true),
        requires_prepare: None,
        algo: HASH_ALGORITHM.to_string(),
        files: base_added.files,
        side_effects: None,
        remote_side_effects_quarantine: None,
        tar_integrity: None,
    };
    let index = StoreIndex::open(store_dir.root()).expect("open index");
    index.set("large-pkg-key", &base_index).expect("seed base index");
    drop(index);

    write(&pkg_dir.path().join("lib/f_0.js"), "modified-0\n");
    write(&pkg_dir.path().join("lib/f_1.js"), "modified-1\n");
    fs::remove_file(pkg_dir.path().join("lib/f_2.js")).expect("delete f_2");
    fs::remove_file(pkg_dir.path().join("lib/f_3.js")).expect("delete f_3");
    write(&pkg_dir.path().join("build/new_a.node"), "new-a\n");
    write(&pkg_dir.path().join("build/new_b.node"), "new-b\n");
    #[cfg(unix)]
    fs::set_permissions(pkg_dir.path().join("lib/f_4.js"), fs::Permissions::from_mode(0o755))
        .expect("chmod f_4");

    let (writer, writer_task) = StoreIndexWriter::spawn(&store_dir);
    let diff = upload_with_diff(&store_dir, pkg_dir.path(), "large-pkg-key", "engine", &writer)
        .expect("upload_with_diff")
        .expect("diff computed");
    drop(writer);
    writer_task.await.expect("join writer").expect("flush writer");

    let added_keys: BTreeSet<String> = diff.added
        .expect("added entries")
        .into_keys()
        .collect();
    let expected_added: BTreeSet<String> =
        ["build/new_a.node", "build/new_b.node", "lib/f_0.js", "lib/f_1.js"]
            .into_iter()
            .chain(cfg!(unix).then_some("lib/f_4.js"))
            .map(str::to_string)
            .collect();
    assert_eq!(added_keys, expected_added);
    assert_eq!(diff.deleted, Some(vec!["lib/f_2.js".to_string(), "lib/f_3.js".to_string()]));
}

#[test]
fn non_regular_entry_replaced_with_directory_is_skipped() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    let swapped = pkg_dir.path().join("entry");
    write(&swapped, "temp");
    let collected = collect_pending_entries(pkg_dir.path(), None).expect("collect");
    fs::remove_file(&swapped).expect("remove regular file");
    fs::create_dir_all(&swapped).expect("replace with directory");

    let files = ingest_serial(&store_dir, &collected).expect("ingest swapped dir");
    assert!(files.is_empty(), "non-regular entry should be skipped, got: {files:?}");
}

#[test]
fn parallel_propagates_write_cas_error() {
    let tmp = tempdir().expect("create store tmp");
    let store_dir = StoreDir::from(tmp.path().to_path_buf());
    fs::create_dir_all(store_dir.root()).expect("create store root");
    // Blocking `<store>/files` with a regular file forces `WriteCas` to fail.
    fs::write(store_dir.root().join("files"), "not-a-dir").expect("create blocking file");

    let pkg_dir = tempdir().expect("create pkg dir");
    for index in 0..64 {
        write(
            &pkg_dir
                .path()
                .join(format!("f_{index}.txt")),
            &format!("p{index}"),
        );
    }

    let err = add_files_from_dir(&store_dir, pkg_dir.path());
    assert!(
        matches!(err, Err(AddFilesFromDirError::WriteCas(_))),
        "expected WriteCas error, got: {err:?}",
    );
}

#[test]
fn parallel_propagates_read_file_error() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    for index in 0..100 {
        write(
            &pkg_dir
                .path()
                .join(format!("f_{index}.txt")),
            &format!("p{index}"),
        );
    }
    let missing = pkg_dir.path().join("sub/missing.txt");
    write(&missing, "ephemeral");
    let collected = collect_pending_entries(pkg_dir.path(), None).expect("collect");
    let expected_path = collected.canonical_root.join("sub/missing.txt");
    fs::remove_file(&missing).expect("remove file before parallel ingestion");

    let err = ingest_parallel(&store_dir, &collected);
    assert!(
        matches!(
            err,
            Err(AddFilesFromDirError::ReadFile { ref path, ref source })
                if path == &expected_path && source.kind() == std::io::ErrorKind::NotFound
        ),
        "expected NotFound ReadFile error for {}, got: {err:?}",
        expected_path.display(),
    );
}

#[cfg(unix)]
#[test]
fn post_walk_outside_symlink_swap_is_rejected() {
    use sha2::{
        Digest,
        Sha512,
    };

    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    let outside = tempdir().expect("create outside dir");
    let secret = outside.path().join("secret.txt");
    let secret_bytes = "TOP_SECRET_OUTSIDE_FILE";
    write(&secret, secret_bytes);
    write(&outside.path().join("dir/nested.txt"), secret_bytes);

    for index in 0..64 {
        write(
            &pkg_dir
                .path()
                .join(format!("f_{index}.txt")),
            &format!("ok-{index}"),
        );
    }
    let victim_file = pkg_dir.path().join("victim.txt");
    let victim_dir_file = pkg_dir.path().join("sub/nested.txt");
    write(&victim_file, "initial");
    write(&victim_dir_file, "initial-dir");

    let collected = collect_pending_entries(pkg_dir.path(), None).expect("collect");

    fs::remove_file(&victim_file).expect("remove victim file");
    unix_fs::symlink(&secret, &victim_file).expect("replace file with outside symlink");
    fs::remove_dir_all(pkg_dir.path().join("sub")).expect("remove sub dir");
    unix_fs::symlink(outside.path().join("dir"), pkg_dir.path().join("sub"))
        .expect("replace dir with outside symlink");

    let files = ingest_parallel(&store_dir, &collected).expect("ingest parallel");
    assert_eq!(files.len(), 64);
    assert!(!files.contains_key("victim.txt"));
    assert!(!files.contains_key("sub/nested.txt"));
    let secret_cas = store_dir.cas_file_path(Sha512::digest(secret_bytes.as_bytes()), false);
    assert!(!secret_cas.exists(), "outside secret must never enter CAFS");
}

#[cfg(unix)]
#[test]
fn fifo_entries_direct_and_post_walk_are_skipped_without_blocking() {
    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    for index in 0..64 {
        write(
            &pkg_dir
                .path()
                .join(format!("f_{index}.txt")),
            &format!("ok-{index}"),
        );
    }
    let pre_fifo = pkg_dir.path().join("pre.fifo");
    pnpm_ffi_fs::create_fifo(&pre_fifo, pnpm_ffi_fs::FileMode::from_mode(0o644))
        .expect("create pre-walk fifo");

    let e2e = add_files_from_dir(&store_dir, pkg_dir.path()).expect("e2e walk skips fifo");
    assert_eq!(e2e.files.len(), 64);
    assert!(!e2e.files.contains_key("pre.fifo"));

    let victim = pkg_dir.path().join("swapped.fifo");
    write(&victim, "regular-before-walk");
    let collected = collect_pending_entries(pkg_dir.path(), None).expect("collect");
    fs::remove_file(&victim).expect("remove victim");
    pnpm_ffi_fs::create_fifo(&victim, pnpm_ffi_fs::FileMode::from_mode(0o644))
        .expect("replace victim with fifo");

    let files = ingest_parallel(&store_dir, &collected).expect("parallel ingest skips fifo");
    assert_eq!(files.len(), 64);
    assert!(!files.contains_key("swapped.fifo"));
}

// APFS on Apple targets rejects non-UTF-8 paths at creation with `EILSEQ`.
#[cfg(all(unix, not(target_vendor = "apple")))]
#[test]
fn non_utf8_filename_is_ingested() {
    use std::{
        ffi::OsStr,
        os::unix::ffi::OsStrExt,
    };

    let (_tmp, store_dir) = make_store();
    let pkg_dir = tempdir().expect("create pkg dir");
    for index in 0..32 {
        write(
            &pkg_dir
                .path()
                .join(format!("ok_{index}.txt")),
            &format!("ok-{index}"),
        );
    }
    let non_utf8_dir = pkg_dir
        .path()
        .join(OsStr::from_bytes(b"sub-\xff-dir"));
    fs::create_dir_all(&non_utf8_dir).expect("create non-utf8 dir");
    let non_utf8_file = non_utf8_dir.join(OsStr::from_bytes(b"bad-\xff-name.txt"));
    fs::write(&non_utf8_file, b"raw-bytes").expect("write non-utf8 file");

    let added = add_files_from_dir(&store_dir, pkg_dir.path()).expect("ingest non-utf8 path");
    assert_eq!(added.files.len(), 33);
    let expected = store_dir.write_cas_file(b"raw-bytes", false).expect("cas write");
    let rep = char::REPLACEMENT_CHARACTER;
    let lossy_key = format!("sub-{rep}-dir/bad-{rep}-name.txt");
    assert_eq!(added.files[&lossy_key].digest, expected.index_entry(0o644, None).digest);
}
