use std::io::{
    Cursor,
    Write,
};

use pnpm_lockfile::BinaryArchive;
use pretty_assertions::assert_eq;

use super::{
    ArchiveFile,
    list_archive_files,
};

fn tar(entries: &[(&str, u32)]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, mode) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(*mode);
        header.set_entry_type(tar::EntryType::Regular);
        // Written raw: `set_path` would drop a leading `./`.
        header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
        header.set_cksum();
        builder
            .append(&header, &b"x"[..])
            .unwrap();
    }
    builder.into_inner().unwrap()
}

fn file(path: &str, executable: bool) -> ArchiveFile {
    ArchiveFile { path: path.to_string(), executable }
}

#[test]
fn a_tar_gz_lists_its_files_without_the_top_level_directory() {
    let tar = tar(&[("tool-1.0.0/tool", 0o755), ("tool-1.0.0/README.md", 0o644)]);
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&tar).unwrap();
    let files = list_archive_files(&encoder.finish().unwrap(), BinaryArchive::Tarball, "u");
    assert_eq!(files.unwrap(), [file("tool", true), file("README.md", false)]);
}

/// gzip allows several members in one stream, and extraction reads them all.
#[test]
fn a_tar_gz_lists_the_files_of_every_gzip_member() {
    let tar = tar(&[("tool-1.0.0/README.md", 0o644), ("tool-1.0.0/tool", 0o755)]);
    let mut bytes = Vec::new();
    for member in [&tar[..1024], &tar[1024..]] {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(member).unwrap();
        bytes.extend(encoder.finish().unwrap());
    }
    let files = list_archive_files(&bytes, BinaryArchive::Tarball, "u");
    assert_eq!(files.unwrap(), [file("README.md", false), file("tool", true)]);
}

/// Extraction installs a `.tgz` whose gzip stream is followed by zero
/// padding, so the listing reads it too.
#[test]
fn a_tar_gz_followed_by_zero_padding_lists_its_files() {
    let tar = tar(&[("tool-1.0.0/tool", 0o755)]);
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&tar).unwrap();
    let mut bytes = encoder.finish().unwrap();
    bytes.extend([0; 16]);
    let files = list_archive_files(&bytes, BinaryArchive::Tarball, "u");
    assert_eq!(files.unwrap(), [file("tool", true)]);
}

/// A leading `./` is the component that extraction removes.
#[test]
fn a_tar_xz_lists_its_files_as_extraction_stores_them() {
    let tar = tar(&[("./tool-1.0.0/tool", 0o755)]);
    let mut writer =
        lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(1)).unwrap();
    writer.write_all(&tar).unwrap();
    let files = list_archive_files(&writer.finish().unwrap(), BinaryArchive::TarXz, "u");
    assert_eq!(files.unwrap(), [file("tool-1.0.0/tool", true)]);
}

#[test]
fn a_tar_xz_with_a_damaged_trailer_is_rejected() {
    let tar = tar(&[("tool-1.0.0/tool", 0o755)]);
    let mut writer =
        lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(1)).unwrap();
    writer.write_all(&tar).unwrap();
    let archive = writer.finish().unwrap();
    let error = list_archive_files(&archive[..archive.len() - 4], BinaryArchive::TarXz, "u");
    assert!(matches!(error, Err(crate::TarballError::ReadTarballEntries(_))), "{error:?}");
}

#[test]
fn a_tar_zst_lists_its_files_without_the_top_level_directory() {
    let tar = tar(&[("tool-1.0.0/tool", 0o755), ("tool-1.0.0/README.md", 0o644)]);
    let archive = zstd::encode_all(tar.as_slice(), 1).unwrap();
    let files = list_archive_files(&archive, BinaryArchive::TarZst, "u").unwrap();
    dbg!(&files);
    assert_eq!(files, [file("tool", true), file("README.md", false)]);
}

/// The damage is in a second zstd frame, after the end of the tar.
#[test]
fn a_tar_zst_whose_stream_is_damaged_after_the_tar_is_rejected() {
    let tar = tar(&[("tool-1.0.0/tool", 0o755)]);
    let mut archive = zstd::encode_all(tar.as_slice(), 1).unwrap();
    let trailer = zstd::encode_all(&[0u8; 4096][..], 1).unwrap();
    archive.extend_from_slice(&trailer[..trailer.len() - 2]);
    let error = list_archive_files(&archive, BinaryArchive::TarZst, "u");
    assert!(matches!(error, Err(crate::TarballError::DecompressDownload { .. })), "{error:?}");
}

/// The archive records Unix modes on every host, as one built on Linux does.
#[test]
fn a_zip_keeps_its_paths_and_reads_unix_modes() {
    let mut buffer = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(Cursor::new(&mut buffer));
        let options = |mode| {
            zip::write::FileOptions::<()>::default()
                .compression_method(zip::CompressionMethod::Stored)
                .system(zip::System::Unix)
                .unix_permissions(mode)
        };
        writer
            .add_directory("tool-1.0.0/", options(0o755))
            .unwrap();
        writer
            .start_file("tool-1.0.0/tool.exe", options(0o644))
            .unwrap();
        writer
            .start_file("tool-1.0.0/tool", options(0o755))
            .unwrap();
        writer.finish().unwrap();
    }
    let files = list_archive_files(&buffer, BinaryArchive::Zip, "u");
    assert_eq!(files.unwrap(), [file("tool-1.0.0/tool.exe", false), file("tool-1.0.0/tool", true)]);
}

#[test]
fn a_repeated_path_is_listed_as_its_last_entry() {
    let tar = tar(&[("tool-1.0.0/tool", 0o644), ("tool-1.0.0/tool", 0o755)]);
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&tar).unwrap();
    let files = list_archive_files(&encoder.finish().unwrap(), BinaryArchive::Tarball, "u");
    assert_eq!(files.unwrap(), [file("tool", true)]);
}

#[test]
fn a_program_is_not_an_archive() {
    assert_eq!(list_archive_files(b"\x7fELF", BinaryArchive::File, "u").unwrap(), []);
}

#[test]
fn a_zip_link_is_not_listed() {
    let mut buffer = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(Cursor::new(&mut buffer));
        let options = zip::write::FileOptions::<()>::default()
            .compression_method(zip::CompressionMethod::Stored)
            .system(zip::System::Unix);
        writer.add_symlink("bin/tool", "../real-tool", options).unwrap();
        writer
            .start_file("real-tool", options.unix_permissions(0o755))
            .unwrap();
        writer.finish().unwrap();
    }
    let files = list_archive_files(&buffer, BinaryArchive::Zip, "u");
    assert_eq!(files.unwrap(), [file("real-tool", true)]);
}

/// Extraction keeps the last entry of a path, so a link after a program
/// replaces it. Two names that clean to one path stand in for a repeated
/// name, which the zip writer refuses.
#[test]
fn a_zip_link_replaces_an_earlier_program_at_its_path() {
    let mut buffer = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(Cursor::new(&mut buffer));
        let options = zip::write::FileOptions::<()>::default()
            .compression_method(zip::CompressionMethod::Stored)
            .system(zip::System::Unix);
        writer
            .start_file("bin/tool", options.unix_permissions(0o755))
            .unwrap();
        writer.add_symlink("./bin/tool", "../elsewhere", options).unwrap();
        writer.finish().unwrap();
    }
    let files = list_archive_files(&buffer, BinaryArchive::Zip, "u");
    assert_eq!(files.unwrap(), []);
}

/// A Windows separator names the same path as a forward slash, as
/// extraction reads it.
#[test]
fn a_zip_path_with_windows_separators_is_one_path() {
    let mut buffer = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(Cursor::new(&mut buffer));
        let options = zip::write::FileOptions::<()>::default()
            .compression_method(zip::CompressionMethod::Stored)
            .system(zip::System::Unix);
        writer
            .start_file(r"bin\tool", options.unix_permissions(0o755))
            .unwrap();
        writer
            .start_file(r"bin\helper", options.unix_permissions(0o755))
            .unwrap();
        writer.add_symlink("bin/tool", "../elsewhere", options).unwrap();
        writer.finish().unwrap();
    }
    let files = list_archive_files(&buffer, BinaryArchive::Zip, "u");
    assert_eq!(files.unwrap(), [file("bin/helper", true)]);
}
