use super::ArchiveLinks;
use crate::{
    ArchiveLimit,
    TarLimits,
    TarballError,
    extract::{
        extract_tarball_entries_streaming,
        extract_tarball_entries_with_bins,
    },
    zip_archive::extract_zip_entries,
};
use pnpm_store_dir::{
    PackageFilesIndex,
    StoreDir,
};
use pretty_assertions::assert_eq;
use std::io::{
    Cursor,
    Write,
};
use tempfile::tempdir;

enum Entry<'a> {
    File(&'a str, &'a [u8], u32),
    Symlink(&'a str, &'a str),
    HardLink(&'a str, &'a str),
}

fn tar(entries: &[Entry<'_>]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for entry in entries {
        let mut header = tar::Header::new_gnu();
        match entry {
            Entry::File(path, data, mode) => {
                header.set_size(data.len() as u64);
                header.set_mode(*mode);
                header.set_cksum();
                tar.append_data(&mut header, path, *data).unwrap();
            }
            Entry::Symlink(path, target) | Entry::HardLink(path, target) => {
                header.set_entry_type(match entry {
                    Entry::Symlink(..) => tar::EntryType::Symlink,
                    _ => tar::EntryType::Link,
                });
                header.set_size(0);
                header.set_mode(0o777);
                tar.append_link(&mut header, path, target).unwrap();
            }
        }
    }
    tar.into_inner().unwrap()
}

/// Extract `archive` the buffered way and the streaming way, check that both
/// agree, and return the files as `(path, content, mode)`.
fn extract(archive: &[u8], limits: TarLimits) -> Result<Vec<(String, Vec<u8>, u32)>, TarballError> {
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let buffered = extract_tarball_entries_with_bins(archive, limits, &store_dir, None)
        .map(|(paths, index, _)| files_of(&paths, &index));
    let streamed =
        extract_tarball_entries_streaming(Cursor::new(archive), limits, &store_dir, None)
            .map(|(paths, index, _)| files_of(&paths, &index));
    match (buffered, streamed) {
        (Ok(buffered), Ok(streamed)) => {
            assert_eq!(buffered, streamed);
            Ok(buffered)
        }
        (Err(buffered), Err(streamed)) => {
            assert_eq!(buffered.to_string(), streamed.to_string());
            Err(buffered)
        }
        (buffered, streamed) => panic!("buffered {buffered:?}, streamed {streamed:?}"),
    }
}

fn files_of(paths: &pnpm_fs::CasPaths, index: &PackageFilesIndex) -> Vec<(String, Vec<u8>, u32)> {
    let mut files = paths
        .iter()
        .map(|(path, file)| {
            (path.clone(), std::fs::read(&file.path).unwrap(), index.files[path].mode)
        })
        .collect::<Vec<_>>();
    files.sort();
    files
}

fn keys(files: &[(String, Vec<u8>, u32)]) -> Vec<&str> {
    files
        .iter()
        .map(|(path, ..)| path.as_str())
        .collect()
}

fn copying_links() -> TarLimits {
    TarLimits::default().with_links(ArchiveLinks::Copy)
}

#[test]
fn links_to_files_are_stored_as_copies_of_their_targets() {
    let archive = tar(&[
        Entry::File("sdk-1.0/bin/clang-23", b"clang", 0o755),
        Entry::Symlink("sdk-1.0/bin/clang", "clang-23"),
        Entry::Symlink("sdk-1.0/bin/clang++", "./clang"),
        Entry::Symlink("sdk-1.0/share/cc", "../bin/clang"),
        Entry::HardLink("sdk-1.0/bin/ld", "sdk-1.0/bin/clang-23"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert_eq!(
        files,
        [
            ("bin/clang", b"clang", 0o755),
            ("bin/clang++", b"clang", 0o755),
            ("bin/clang-23", b"clang", 0o755),
            ("bin/ld", b"clang", 0o755),
            ("share/cc", b"clang", 0o755),
        ]
        .map(|(path, data, mode)| (path.to_string(), data.to_vec(), mode)),
    );
}

#[test]
fn a_link_to_a_directory_copies_the_directory_with_its_links() {
    let archive = tar(&[
        Entry::Symlink("sdk/lib/current", "v1"),
        Entry::File("sdk/lib/v1/libx.so.1", b"x", 0o644),
        Entry::Symlink("sdk/lib/v1/libx.so", "libx.so.1"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert_eq!(
        keys(&files),
        ["lib/current/libx.so", "lib/current/libx.so.1", "lib/v1/libx.so", "lib/v1/libx.so.1"],
    );
}

#[test]
fn links_that_leave_the_archive_name_nothing_or_loop_are_left_out() {
    let archive = tar(&[
        Entry::File("sdk/bin/tool", b"tool", 0o755),
        Entry::Symlink("sdk/bin/up", "../../outside"),
        Entry::Symlink("sdk/bin/absolute", "/etc/passwd"),
        Entry::Symlink("sdk/bin/root", ".."),
        Entry::Symlink("sdk/bin/missing", "nothing"),
        Entry::Symlink("sdk/bin/ping", "pong"),
        Entry::Symlink("sdk/bin/pong", "ping"),
        Entry::HardLink("sdk/bin/hard", "/etc/passwd"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert_eq!(keys(&files), ["bin/tool"]);
}

#[test]
fn a_link_to_a_directory_that_holds_it_is_followed_once() {
    let archive = tar(&[
        Entry::File("sdk/bin/tool", b"tool", 0o755),
        Entry::Symlink("sdk/bin/self", "../bin"),
        Entry::Symlink("sdk/a/to-b", "../b"),
        Entry::Symlink("sdk/b/to-a", "../a"),
        Entry::File("sdk/b/file", b"file", 0o644),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert_eq!(
        keys(&files),
        ["a/to-b/file", "b/file", "b/to-a/to-b/file", "bin/self/tool", "bin/tool"],
    );
}

#[test]
fn a_link_through_a_linked_directory_is_followed() {
    let archive = tar(&[
        Entry::File("sdk/lib/v1/libx.so.1", b"x", 0o644),
        Entry::Symlink("sdk/lib/current", "v1"),
        Entry::Symlink("sdk/bin/libx", "../lib/current/libx.so.1"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert_eq!(keys(&files), ["bin/libx", "lib/current/libx.so.1", "lib/v1/libx.so.1"]);
}

#[test]
fn links_are_left_out_unless_the_extraction_copies_them() {
    let archive = tar(&[
        Entry::File("sdk/bin/clang-23", b"clang", 0o755),
        Entry::Symlink("sdk/bin/clang", "clang-23"),
        Entry::HardLink("sdk/bin/ld", "sdk/bin/clang-23"),
    ]);
    let files = extract(&archive, TarLimits::default()).unwrap();
    assert_eq!(keys(&files), ["bin/clang-23"]);
}

#[test]
fn copies_may_not_outnumber_the_entries_of_the_archive() {
    let archive = tar(&[
        Entry::File("sdk/d/1", b"1", 0o644),
        Entry::File("sdk/d/2", b"2", 0o644),
        Entry::File("sdk/d/3", b"3", 0o644),
        Entry::Symlink("sdk/e", "d"),
        Entry::Symlink("sdk/f", "d"),
    ]);
    let error = extract(&archive, copying_links()).unwrap_err();
    assert!(matches!(error, TarballError::ArchiveLimit(ArchiveLimit::LinkCopies)), "{error:?}");
}

#[test]
fn copies_count_toward_the_payload_limit() {
    let archive =
        tar(&[Entry::File("sdk/big", &[0; 600], 0o644), Entry::Symlink("sdk/alias", "big")]);
    let error = extract(&archive, TarLimits::new(1000).with_links(ArchiveLinks::Copy)).unwrap_err();
    assert!(matches!(error, TarballError::ArchiveLimit(ArchiveLimit::Payload(1000))), "{error:?}");
}

#[test]
fn a_symbolic_link_in_a_zip_is_stored_as_a_copy_of_its_target_or_left_out() {
    let mut buffer = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(Cursor::new(&mut buffer));
        let options = zip::write::FileOptions::<()>::default()
            .compression_method(zip::CompressionMethod::Stored)
            .system(zip::System::Unix)
            .unix_permissions(0o755);
        writer.start_file("sdk/bin/clang-23", options).unwrap();
        writer.write_all(b"clang").unwrap();
        writer.add_symlink("sdk/bin/clang", "clang-23", options).unwrap();
        writer.add_symlink("sdk/bin/out", "../../outside", options).unwrap();
        writer.finish().unwrap();
    }
    let extract = |links: ArchiveLinks| {
        let directory = tempdir().unwrap();
        let store_dir = StoreDir::from(directory.path().to_path_buf());
        let mut archive = zip::ZipArchive::new(Cursor::new(buffer.clone())).unwrap();
        let (paths, index) = extract_zip_entries(
            &mut archive,
            "https://example.com/sdk.zip",
            &store_dir,
            Some("sdk"),
            None,
            TarLimits::default().with_links(links),
        )
        .unwrap();
        files_of(&paths, &index)
    };
    assert_eq!(
        extract(ArchiveLinks::Copy),
        [("bin/clang", b"clang", 0o755), ("bin/clang-23", b"clang", 0o755)].map(
            |(path, data, mode)| (path.to_string(), data.to_vec(), mode)
        ),
    );
    assert_eq!(
        extract(ArchiveLinks::Skip),
        [("bin/clang-23".to_string(), b"clang".to_vec(), 0o755)],
    );
}

#[test]
fn a_parent_segment_after_a_link_applies_to_where_the_link_leads() {
    let archive = tar(&[
        Entry::File("sdk/versions/tool", b"versioned", 0o755),
        Entry::File("sdk/versions/v1/libx", b"x", 0o644),
        Entry::File("sdk/lib/tool", b"unrelated", 0o755),
        Entry::Symlink("sdk/lib/current", "../versions/v1"),
        Entry::Symlink("sdk/bin/tool", "../lib/current/../tool"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    let tool = files
        .iter()
        .find(|(path, ..)| path == "bin/tool")
        .unwrap();
    assert_eq!(tool.1, b"versioned");
}

#[test]
fn the_last_entry_at_a_path_wins() {
    let archive = tar(&[
        Entry::File("sdk/old", b"old", 0o755),
        Entry::File("sdk/new", b"new", 0o755),
        Entry::Symlink("sdk/link-then-file", "old"),
        Entry::File("sdk/link-then-file", b"file", 0o755),
        Entry::File("sdk/file-then-link", b"file", 0o755),
        Entry::Symlink("sdk/file-then-link", "new"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    let content = |name: &str| {
        files
            .iter()
            .find(|(path, ..)| path == name)
            .map(|(_, data, _)| data.clone())
            .unwrap()
    };
    assert_eq!(content("link-then-file"), b"file");
    assert_eq!(content("file-then-link"), b"new");
}

#[test]
fn a_symbolic_link_with_a_backslash_is_left_out() {
    let archive = tar(&[
        Entry::File("sdk/bin/tool", b"tool", 0o755),
        Entry::Symlink("sdk/bin/windows", r"..\..\outside"),
        Entry::Symlink("sdk/bin/drive", "C:/outside"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert_eq!(keys(&files), ["bin/tool"]);
}

#[test]
fn a_long_chain_of_directory_links_stops_at_the_nesting_limit() {
    let mut entries = vec![Entry::File("sdk/d0/file", b"file", 0o644)];
    let links: Vec<(String, String)> = (1..200)
        .map(|index| (format!("sdk/d{index}/next"), format!("../d{}", index - 1)))
        .collect();
    entries.extend(links.iter().map(|(path, target)| Entry::Symlink(path, target)));
    let files = extract(&tar(&entries), copying_links()).unwrap();
    let keys = keys(&files);
    assert!(keys.contains(&"d1/next/file"));
    let deepest = keys
        .iter()
        .map(|path| path.matches("next").count())
        .max()
        .unwrap();
    assert!((1..=40).contains(&deepest), "{deepest}");
}

#[test]
fn links_that_revisit_directories_run_out_of_steps() {
    let names: Vec<(String, String, String)> = (0..30)
        .map(|level| {
            (format!("sdk/d{level}/a"), format!("sdk/d{level}/b"), format!("../d{}", level + 1))
        })
        .collect();
    let mut entries = vec![Entry::File("sdk/d30/keep", b"", 0o644)];
    for (left, right, target) in &names {
        entries.push(Entry::Symlink(left, target));
        entries.push(Entry::Symlink(right, target));
    }
    let error = extract(&tar(&entries), copying_links()).unwrap_err();
    assert!(
        matches!(
            error,
            TarballError::ArchiveLimit(ArchiveLimit::LinkSteps | ArchiveLimit::LinkCopies)
        ),
        "{error:?}",
    );
}

#[test]
fn a_link_with_many_segments_is_followed_within_the_step_budget() {
    let deep = "a/".repeat(1500);
    let target = format!("{deep}file");
    let archive = tar(&[
        Entry::File(&format!("sdk/{target}"), b"deep", 0o644),
        Entry::Symlink("sdk/alias", &target),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert!(keys(&files).contains(&"alias"));
}

#[test]
fn copies_whose_paths_are_ignored_are_left_out() {
    let archive = tar(&[
        Entry::File("sdk/lib/v1/keep", b"keep", 0o644),
        Entry::File("sdk/lib/v1/drop", b"drop", 0o644),
        Entry::Symlink("sdk/lib/current", "v1"),
    ]);
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let ignore = |path: &str| path.ends_with("/drop") && path.starts_with("lib/current");
    let (paths, index, _) =
        extract_tarball_entries_with_bins(&archive, copying_links(), &store_dir, Some(&ignore))
            .unwrap();
    assert_eq!(keys(&files_of(&paths, &index)), ["lib/current/keep", "lib/v1/drop", "lib/v1/keep"]);
}

/// tar spells a hard link's target as it spelled the member, so both are
/// cleaned alike, here with the leading `.` that stands for the stripped
/// directory.
#[test]
fn a_hard_link_reaches_a_member_spelled_with_a_leading_dot() {
    let mut builder = tar::Builder::new(Vec::new());
    let mut append_raw = |name: &[u8], entry_type, target: &[u8]| {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(entry_type);
        let data: &[u8] = if target.is_empty() { b"real" } else { b"" };
        header.set_size(data.len() as u64);
        header.set_mode(0o755);
        // Written raw: `set_path` and `set_link_name` drop a leading `./`.
        header.as_old_mut().name[..name.len()].copy_from_slice(name);
        header.as_old_mut().linkname[..target.len()].copy_from_slice(target);
        header.set_cksum();
        builder.append(&header, data).unwrap();
    };
    append_raw(b"./sdk/bin/real", tar::EntryType::Regular, b"");
    append_raw(b"./sdk/bin/alias", tar::EntryType::Link, b"./sdk/bin/real");
    let files = extract(&builder.into_inner().unwrap(), copying_links()).unwrap();
    assert_eq!(keys(&files), ["sdk/bin/alias", "sdk/bin/real"]);
}

#[test]
fn a_hard_link_whose_target_a_later_entry_replaces_is_left_out() {
    let archive = tar(&[
        Entry::File("sdk/bin/tool", b"first", 0o755),
        Entry::HardLink("sdk/bin/alias", "sdk/bin/tool"),
        Entry::File("sdk/bin/tool", b"second", 0o644),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert_eq!(keys(&files), ["bin/tool"]);
}

#[test]
fn a_link_that_reaches_nothing_still_replaces_an_earlier_file() {
    let archive = tar(&[
        Entry::File("sdk/bin/tool", b"tool", 0o755),
        Entry::Symlink("sdk/bin/tool", "missing"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert_eq!(keys(&files), Vec::<&str>::new());
}

#[test]
fn ignored_copies_do_not_count_toward_the_limits() {
    let archive = tar(&[
        Entry::File("sdk/d/1", b"1", 0o644),
        Entry::File("sdk/d/2", b"2", 0o644),
        Entry::File("sdk/d/3", b"3", 0o644),
        Entry::Symlink("sdk/e", "d"),
        Entry::Symlink("sdk/f", "d"),
    ]);
    let directory = tempdir().unwrap();
    let store_dir = StoreDir::from(directory.path().to_path_buf());
    let ignore =
        |path: &str| (path.starts_with("e/") || path.starts_with("f/")) && !path.ends_with('1');
    let (paths, index, _) =
        extract_tarball_entries_with_bins(&archive, copying_links(), &store_dir, Some(&ignore))
            .unwrap();
    assert_eq!(keys(&files_of(&paths, &index)), ["d/1", "d/2", "d/3", "e/1", "f/1"]);
}

#[test]
fn entries_under_a_link_are_where_the_link_leads() {
    let archive = tar(&[
        Entry::File("sdk/d/x/a", b"old", 0o644),
        Entry::File("sdk/d/y/a", b"new", 0o644),
        Entry::Symlink("sdk/d/x", "y"),
        Entry::Symlink("sdk/a", "d"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    let copy = files
        .iter()
        .find(|(path, ..)| path == "a/x/a")
        .unwrap();
    assert_eq!(copy.1, b"new");
}

#[test]
fn a_link_in_a_linked_directory_is_followed_from_where_that_directory_leads() {
    let archive = tar(&[
        Entry::File("sdk/lib/y", b"y", 0o644),
        Entry::Symlink("sdk/lib64", "lib"),
        Entry::Symlink("sdk/lib64/x", "y"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert!(keys(&files).contains(&"lib64/x"), "{:?}", keys(&files));
}

#[test]
fn an_absolute_hard_link_is_left_out() {
    let archive = tar(&[
        Entry::File("sdk/bin/tool", b"tool", 0o755),
        Entry::HardLink("sdk/bin/absolute", "/sdk/bin/tool"),
        Entry::HardLink("sdk/bin/relative", "sdk/bin/tool"),
    ]);
    let files = extract(&archive, copying_links()).unwrap();
    assert_eq!(keys(&files), ["bin/relative", "bin/tool"]);
}
