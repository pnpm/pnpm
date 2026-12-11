use super::{
    EnsureFileError,
    TempFile,
    create_exclusive_temp_file,
    ensure_file,
    ensure_file_atomically,
    file_equals_bytes,
    strip_dash_suffix,
    temp_path_in,
};
use std::{
    fs,
    io,
    path::Path,
};
use tempfile::tempdir;

#[cfg(unix)]
use super::{
    EMFILE,
    ENFILE,
    ensure_cas_file,
    retry_on_fd_pressure,
};
#[cfg(unix)]
use pnpm_ffi_fs::FileMode;

#[test]
fn stale_repair_keeps_a_completed_blob_readable() {
    struct ObservedSource<'a> {
        path: &'a Path,
        contents: &'a [u8],
        remaining: &'a [u8],
    }

    impl io::Read for ObservedSource<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            assert_eq!(fs::read(self.path)?, self.contents);
            self.remaining.read(buffer)
        }
    }

    let tmp = tempdir().unwrap();
    let path = tmp.path().join("blob");
    let contents = b"complete manifest";
    fs::write(&path, contents).unwrap();
    let mut source = ObservedSource { path: &path, contents, remaining: contents };
    assert!(super::overwrite_file_in_place(&path, &mut source, contents.len() as u64));
    assert_eq!(fs::read(&path).unwrap(), contents);
}

#[test]
fn writes_a_new_file() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("new.txt");

    ensure_file(&path, b"hello", None).expect("new-file write succeeds");

    assert_eq!(fs::read(&path).unwrap(), b"hello");
}

#[test]
fn atomic_variant_publishes_a_new_file_without_leaving_temp_files() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("published.json");

    ensure_file_atomically(&path, b"{}", None).expect("new-file write succeeds");

    assert_eq!(fs::read(&path).unwrap(), b"{}");
    let siblings: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .map(Result::unwrap)
        .map(|value| value.file_name())
        .collect();
    assert_eq!(siblings, vec![std::ffi::OsString::from("published.json")]);
}

#[cfg(unix)]
#[test]
fn atomic_variant_keeps_a_file_that_already_matches() {
    use std::os::unix::fs::MetadataExt as _;
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("published.json");
    fs::write(&path, b"{}").unwrap();
    let inode = fs::metadata(&path).unwrap().ino();

    ensure_file_atomically(&path, b"{}", None).expect("matching contents short-circuit");

    assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
}

#[cfg(unix)]
#[test]
fn atomic_variant_replaces_a_mismatched_file_with_a_new_inode() {
    use std::os::unix::fs::MetadataExt as _;
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("published.json");
    fs::write(&path, b"{\"old\":true}").unwrap();
    let inode = fs::metadata(&path).unwrap().ino();

    ensure_file_atomically(&path, b"{}", None).expect("mismatch is replaced");

    assert_eq!(fs::read(&path).unwrap(), b"{}");
    assert_ne!(fs::metadata(&path).unwrap().ino(), inode, "a reader keeps the old inode's bytes");
}

#[test]
fn existing_target_with_matching_content_is_preserved() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("existing.txt");
    fs::write(&path, b"same").unwrap();

    ensure_file(&path, b"same", None).expect("matching contents should short-circuit");

    assert_eq!(fs::read(&path).unwrap(), b"same");
}

#[test]
fn existing_target_with_wrong_content_is_overwritten_atomically() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("torn.txt");
    fs::write(&path, b"garbage-from-crashed-prior-install").unwrap();

    ensure_file(&path, b"fresh", None).expect("torn blob should be rewritten");

    assert_eq!(fs::read(&path).unwrap(), b"fresh");
    let siblings: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .map(Result::unwrap)
        .map(|value| value.file_name())
        .collect();
    assert_eq!(siblings, vec![std::ffi::OsString::from("torn.txt")]);
}

/// Repairing a corrupt CAS blob with [`ensure_cas_file`] must keep the
/// inode so hard-linked copies (other projects' `node_modules`
/// entries importing the same blob) are healed by the same write
/// (pnpm/pnpm#3445). A rename repair would swap the
/// inode and leave the linked copy corrupt.
#[cfg(unix)]
#[test]
fn cas_repair_preserves_inode_and_heals_hard_links() {
    use std::os::unix::fs::MetadataExt;

    let tmp = tempdir().unwrap();
    let path = tmp.path().join("cas_entry");
    ensure_cas_file(&path, b"original", None).unwrap();
    let linked = tmp.path().join("linked_copy");
    fs::hard_link(&path, &linked).unwrap();
    let ino_before = fs::metadata(&path).unwrap().ino();

    // Editing through the hard link corrupts the store blob in place,
    // changing its size (an appended line), the size-mismatch branch.
    fs::write(&linked, b"hacked from another project").unwrap();

    ensure_cas_file(&path, b"original", None).expect("in-place repair");

    assert_eq!(fs::metadata(&path).unwrap().ino(), ino_before, "inode must survive repair");
    assert_eq!(fs::read(&linked).unwrap(), b"original", "hard-linked copy must be healed");
}

/// Same as above through the same-length byte-mismatch branch, where
/// the size-check short-circuit does not fire.
#[cfg(unix)]
#[test]
fn cas_repair_preserves_inode_for_same_length_corruption() {
    use std::os::unix::fs::MetadataExt;

    let tmp = tempdir().unwrap();
    let path = tmp.path().join("cas_entry");
    ensure_cas_file(&path, b"original", None).unwrap();
    let linked = tmp.path().join("linked_copy");
    fs::hard_link(&path, &linked).unwrap();
    let ino_before = fs::metadata(&path).unwrap().ino();

    fs::write(&linked, b"tampered").unwrap();

    ensure_cas_file(&path, b"original", None).expect("in-place repair");

    assert_eq!(fs::metadata(&path).unwrap().ino(), ino_before, "inode must survive repair");
    assert_eq!(fs::read(&linked).unwrap(), b"original");
}

/// A corrupt blob without the owner-write bit refuses the in-place
/// write open, so the repair falls back to the atomic rename and still
/// restores the content.
#[cfg(unix)]
#[test]
fn cas_repair_of_write_protected_blob_falls_back_to_rename() {
    use std::os::unix::fs::PermissionsExt;

    for mode in [0o444, 0o464] {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("cas_entry");
        ensure_cas_file(&path, b"original", None).unwrap();
        fs::write(&path, b"tampered").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();

        ensure_cas_file(&path, b"original", None).expect("repair of a write-protected blob");

        assert_eq!(fs::read(&path).unwrap(), b"original", "mode {mode:o}");
    }
}

#[test]
fn missing_parent_dir_errors() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("nested/does/not/exist/file.txt");

    let err = ensure_file(&path, b"x", None).expect_err("missing parent should fail");
    match err {
        EnsureFileError::CreateFile { error, .. } => {
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
        }
        other => panic!("expected CreateFile/NotFound, got {other:?}"),
    }
}

/// Unix mode is honoured on the new-file path. Skipped on Windows
/// where the `mode` argument is `#[cfg_attr(windows, allow(unused))]`.
///
/// Asserts the **owner** bits specifically rather than the full
/// `0o777` triplet because `OpenOptionsExt::mode` runs through the
/// process umask, which strips group / other bits on systems with
/// a restrictive default (e.g. `umask 0o077` CI shells). Owner
/// bits are preserved under every sensible umask, so pinning just
/// those keeps the test stable without weakening what it verifies.
#[cfg(unix)]
#[test]
fn unix_mode_is_applied_on_new_files() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempdir().unwrap();
    let path = tmp.path().join("exec.sh");

    ensure_file(&path, b"#!/bin/sh\n", Some(FileMode::from_mode(0o755)))
        .expect("mode-honouring write");

    let mode = fs::metadata(&path)
        .unwrap()
        .permissions()
        .mode()
        & 0o700;
    assert_eq!(mode, 0o700, "owner rwx bits of 0o755 must survive any reasonable umask");
}

#[test]
fn temp_path_strips_exec_suffix() {
    let shard_dir = Path::new("/tmp/store/v11/files/ab");
    let tmp = temp_path_in(shard_dir, &strip_dash_suffix("cdef-exec"));
    let name = tmp
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(name.starts_with("cdefx"), "got {name}");
}

#[test]
fn temp_path_passes_plain_basename_through() {
    let shard_dir = Path::new("/tmp/store/v11/files/ab");
    let tmp = temp_path_in(shard_dir, &strip_dash_suffix("cdef"));
    let name = tmp
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(name.starts_with("cdef"), "got {name}");
    assert_ne!(name, "cdef", "must include pid + counter suffix");
}

/// The exclusive temp helper hands back an open handle inside the
/// requested directory; distinct calls never collide.
#[test]
fn create_exclusive_temp_file_yields_distinct_open_files() {
    use std::io::Write;

    let tmp = tempdir().unwrap();
    let TempFile { path: path_a, file: mut file_a, .. } =
        create_exclusive_temp_file(tmp.path(), "stream", None).expect("first temp file");
    let TempFile { path: path_b, .. } =
        create_exclusive_temp_file(tmp.path(), "stream", None).expect("second temp file");

    assert_ne!(path_a, path_b);
    assert_eq!(path_a.parent().unwrap(), tmp.path());
    file_a.write_all(b"payload").expect("write through the returned handle");
    drop(file_a);
    assert_eq!(fs::read(&path_a).unwrap(), b"payload");
}

/// A symlink at the target path (which on Unix returns `EEXIST`
/// from `open(O_CREAT|O_EXCL)` just like a regular file would)
/// must be scrubbed and replaced with a real regular file even
/// when its target's bytes match what we were about to write.
/// Leaving the symlink in place would fool downstream
/// `fs::hard_link` (which hardlinks the symlink itself on Linux,
/// not the target) and leak non-regular dirents into the CAS.
#[cfg(unix)]
#[test]
fn symlink_at_cas_path_is_scrubbed_to_a_regular_file() {
    let tmp = tempdir().unwrap();
    let real_target = tmp.path().join("other_real_file");
    fs::write(&real_target, b"payload").unwrap();

    let cas_path = tmp.path().join("cas_entry");
    std::os::unix::fs::symlink(&real_target, &cas_path).unwrap();

    ensure_file(&cas_path, b"payload", None).expect("symlink should be scrubbed");

    let meta = fs::symlink_metadata(&cas_path).unwrap();
    assert!(
        meta.file_type().is_file(),
        "cas_path must be a regular file after scrub, got {:?}",
        meta.file_type(),
    );
    assert_eq!(fs::read(&cas_path).unwrap(), b"payload");
    assert_eq!(fs::read(&real_target).unwrap(), b"payload");
}

#[cfg(unix)]
#[test]
fn dangling_symlink_at_cas_path_is_scrubbed_to_a_regular_file() {
    let tmp = tempdir().unwrap();
    let cas_path = tmp.path().join("cas_entry");
    std::os::unix::fs::symlink(tmp.path().join("nonexistent"), &cas_path).unwrap();

    ensure_file(&cas_path, b"fresh", None).expect("dangling link should be scrubbed");

    let meta = fs::symlink_metadata(&cas_path).unwrap();
    assert!(meta.file_type().is_file(), "cas_path must end as a regular file");
    assert_eq!(fs::read(&cas_path).unwrap(), b"fresh");
}

#[test]
fn file_equals_bytes_classifies_match_mismatch_and_length_mismatch() {
    let tmp = tempdir().unwrap();

    let equal = tmp.path().join("equal");
    fs::write(&equal, b"hello world").unwrap();
    assert!(file_equals_bytes(&equal, b"hello world").unwrap());

    let content_diff = tmp.path().join("content_diff");
    fs::write(&content_diff, b"hello world").unwrap();
    assert!(!file_equals_bytes(&content_diff, b"hello WORLD").unwrap());

    // `verify_or_rewrite`'s size-check short-circuits before
    // reaching this function in practice, but the function
    // itself still has to classify correctly if called directly.
    let length_diff = tmp.path().join("length_diff");
    fs::write(&length_diff, b"short").unwrap();
    assert!(!file_equals_bytes(&length_diff, b"longer payload").unwrap());
}

/// Multi-chunk files exercise the inner `read_exact` loop rather
/// than landing entirely in the first 8 KB read. Guards against
/// off-by-one regressions in the chunk-offset math, and confirms
/// a byte flipped in the *last* chunk isn't masked by an early
/// "first-chunk-matched" short-circuit.
#[test]
fn file_equals_bytes_handles_multi_chunk_files() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("big");

    // 20 KB: at least three 8 KB chunks.
    let content: Vec<u8> = (0..20_000_u32)
        .map(|index| (index % 251) as u8)
        .collect();
    fs::write(&path, &content).unwrap();

    assert!(file_equals_bytes(&path, &content).unwrap());

    let mut perturbed = content;
    *perturbed.last_mut().unwrap() ^= 0xff;
    assert!(!file_equals_bytes(&path, &perturbed).unwrap());
}

#[cfg(unix)]
#[test]
fn retry_on_fd_pressure_retries_emfile_and_enfile_until_success() {
    for errno in [EMFILE, ENFILE] {
        let attempts = std::cell::Cell::new(0);
        let result = retry_on_fd_pressure(|| {
            let attempt = attempts.get();
            attempts.set(attempt + 1);
            if attempt < 2 { Err(io::Error::from_raw_os_error(errno)) } else { Ok("ok") }
        });
        assert_eq!(result.unwrap(), "ok");
        assert_eq!(attempts.get(), 3, "errno {errno} should have been retried twice");
    }
}

/// Concurrent writers of the same CAS path on a fresh dirent must
/// all return `Ok(())`, produce identical inode observations, and
/// leave a file with the correct content. One writer wins
/// `O_CREAT|O_EXCL`; the rest take `verify_or_rewrite`. With the
/// per-path mutex, the late-comers see the winner's fully-written
/// file and take the byte-match fast path, so the inode never
/// changes. Without it, a late-comer can race into the atomic write
/// on a partial size, swap the inode, and the per-writer
/// observations below can diverge under a multi-rename race.
///
/// Note this is a smoke test, not a strict regression test: any
/// observation taken *after* the write returns has already
/// missed the rename window, so a single-rename race typically
/// converges on one final inode and slips past. It catches the
/// multi-rename case and validates the "no deadlock, all writers
/// see correct content" baseline.
#[cfg(unix)]
#[test]
fn concurrent_writers_of_same_path_do_not_swap_the_inode() {
    use std::{
        os::unix::fs::MetadataExt,
        sync::{
            Arc,
            Barrier,
            Mutex,
        },
        thread,
    };

    let tmp = tempdir().unwrap();
    let path = Arc::new(tmp.path().join("shared"));
    let content: Arc<Vec<u8>> = Arc::new(vec![0xAB; 1024 * 64]);

    const WRITER_COUNT: usize = 32;
    let barrier = Arc::new(Barrier::new(WRITER_COUNT));
    let observed: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::with_capacity(WRITER_COUNT)));

    let handles: Vec<_> = (0..WRITER_COUNT)
        .map(|_| {
            let path = Arc::clone(&path);
            let content = Arc::clone(&content);
            let barrier = Arc::clone(&barrier);
            let observed = Arc::clone(&observed);
            thread::spawn(move || {
                barrier.wait();
                ensure_file(&path, &content, None).expect("each writer should succeed");
                let ino = fs::metadata(&*path).unwrap().ino();
                observed.lock().unwrap().push(ino);
            })
        })
        .collect();

    for handle in handles {
        handle.join().expect("writer thread should not panic");
    }

    let final_meta = fs::metadata(&*path).unwrap();
    assert_eq!(fs::read(&*path).unwrap(), *content);
    assert_eq!(final_meta.len(), content.len() as u64);
    let observed = observed.lock().unwrap();
    let first = observed[0];
    assert!(
        observed.iter().all(|ino| *ino == first),
        "inode changed during concurrent writes: {observed:?}",
    );
    assert_eq!(final_meta.ino(), first);
}

#[cfg(unix)]
#[test]
fn retry_on_fd_pressure_propagates_non_fd_errors() {
    let attempts = std::cell::Cell::new(0);
    let result: io::Result<()> = retry_on_fd_pressure(|| {
        attempts.set(attempts.get() + 1);
        Err(io::Error::from(io::ErrorKind::NotFound))
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(attempts.get(), 1, "non-fd-pressure errors must not retry");
}

#[cfg(unix)]
#[test]
fn new_files_in_a_group_writable_directory_keep_group_write() {
    use std::os::unix::fs::{
        MetadataExt,
        PermissionsExt,
    };

    let tmp = tempdir().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o2775)).unwrap();
    let parent_gid = fs::metadata(tmp.path()).unwrap().gid();

    let path = tmp.path().join("blob");
    ensure_file(&path, b"data", None).unwrap();
    let meta = fs::metadata(&path).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o664);
    assert_eq!(meta.gid(), parent_gid);

    let exec = tmp.path().join("exec.sh");
    ensure_file(&exec, b"#!/bin/sh\n", Some(FileMode::from_mode(0o755))).unwrap();
    assert_eq!(
        fs::metadata(&exec)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o775,
    );
}

#[cfg(unix)]
#[test]
fn existing_file_keeps_its_mode_owner_and_inode() {
    use std::os::unix::fs::{
        MetadataExt,
        PermissionsExt,
    };

    let tmp = tempdir().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o2775)).unwrap();
    let path = tmp.path().join("blob");
    fs::write(&path, b"same").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o664)).unwrap();
    let before = fs::metadata(&path).unwrap();

    ensure_file(&path, b"same", None).unwrap();
    ensure_cas_file(&path, b"same", Some(FileMode::from_mode(0o755))).unwrap();

    let after = fs::metadata(&path).unwrap();
    assert_eq!(after.uid(), before.uid());
    assert_eq!(after.gid(), before.gid());
    assert_eq!(after.ino(), before.ino());
    assert_eq!(after.permissions().mode() & 0o777, 0o664);
}

#[cfg(unix)]
#[test]
fn private_mode_is_not_widened_in_a_group_writable_directory() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempdir().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o2775)).unwrap();
    let path = tmp.path().join("secret");
    ensure_file(&path, b"x", Some(FileMode::from_mode(0o600))).unwrap();
    assert_eq!(
        fs::metadata(&path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600,
    );
}

#[cfg(unix)]
#[test]
fn new_directories_inherit_group_write_and_setgid() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempdir().unwrap();
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o2775)).unwrap();
    let nested = tmp.path().join("v11/files/ab");
    super::ensure_parent_dir(&nested).unwrap();

    for dir in [tmp.path().join("v11"), tmp.path().join("v11/files"), nested] {
        let mode = fs::metadata(&dir)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & (0o020 | 0o2000), 0o020 | 0o2000, "{dir:?} mode {mode:o}");
    }
    assert_eq!(
        fs::metadata(tmp.path())
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o2775,
    );
}
