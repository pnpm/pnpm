use super::SaveLockfileError;
use crate::{
    Lockfile,
    SymlinkedLockfile,
};
use pretty_assertions::assert_eq;
use std::path::Path;
use tempfile::tempdir;
use text_block_macros::text_block;

#[cfg(windows)]
mod windows;

/// A compact v9 lockfile fixture exercising the `importers` root entry, the
/// `packages` metadata map (registry resolution + engines + hasBin), and
/// the `snapshots` map (including peer-qualified keys and inner
/// `dependencies`).
const LOCKFILE_YAML: &str = text_block! {
    "lockfileVersion: '9.0'"
    ""
    "settings:"
    "  autoInstallPeers: true"
    "  excludeLinksFromLockfile: false"
    ""
    "importers:"
    ""
    "  .:"
    "    dependencies:"
    "      react:"
    "        specifier: ^17.0.2"
    "        version: 17.0.2"
    "      react-dom:"
    "        specifier: ^17.0.2"
    "        version: 17.0.2(react@17.0.2)"
    "    devDependencies:"
    "      typescript:"
    "        specifier: ^5.1.6"
    "        version: 5.1.6"
    ""
    "packages:"
    ""
    "  react-dom@17.0.2:"
    "    resolution: {integrity: sha512-s4h96KtLDUQlsENhMn1ar8t2bEa+q/YAtj8pPPdIjPDGBDIVNsrD9aXNWqspUe6AzKCIG0C1HZZLqLV7qpOBGA==}"
    "    peerDependencies:"
    "      react: 17.0.2"
    ""
    "  react@17.0.2:"
    "    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}"
    "    engines: {node: '>=0.10.0'}"
    ""
    "  typescript@5.1.6:"
    "    resolution: {integrity: sha512-zaWCozRZ6DLEWAWFrVDz1H6FVXzUSfTy5FUMWsQlU8Ym5JP9eO4xkTIROFCQvhQf61z6O/G6ugw3SgAnvvm+HA==}"
    "    engines: {node: '>=14.17'}"
    "    hasBin: true"
    ""
    "snapshots:"
    ""
    "  react-dom@17.0.2(react@17.0.2):"
    "    dependencies:"
    "      react: 17.0.2"
    ""
    "  react@17.0.2: {}"
    ""
    "  typescript@5.1.6: {}"
};

#[test]
fn round_trip_parse_save_parse_preserves_lockfile() {
    let original: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");

    let tmp = tempdir().expect("create tempdir");
    let path = tmp.path().join("pnpm-lock.yaml");
    original.save_to_path(&path, SymlinkedLockfile::Refuse).expect("save lockfile");

    let saved_bytes = std::fs::read_to_string(&path).expect("read saved lockfile");

    // Long single-line scalars (notably `integrity: sha512-...`) must stay plain;
    // pnpm-lock.yaml never uses folded block scalars (`>-`) for them. Guard the
    // formatting invariant that `serialize_yaml` exists to enforce.
    assert!(
        !saved_bytes.contains(">-"),
        "saved lockfile must not contain folded block scalars (`>-`):\n{saved_bytes}",
    );
    assert!(
        saved_bytes.contains("integrity: sha512-"),
        "saved lockfile must keep `integrity: sha512-` as a plain scalar:\n{saved_bytes}",
    );

    let reparsed: Lockfile = serde_saphyr::from_str(&saved_bytes).expect("reparse lockfile");

    assert_eq!(original, reparsed);
}

/// Byte-for-byte parity: parsing a pnpm-authored v9 lockfile and saving it
/// reproduces the exact bytes pnpm wrote. [`LOCKFILE_YAML`] is laid out the way
/// pnpm's `js-yaml` dumper writes it (blank lines between top-level and
/// section entries, single-quoted ambiguous scalars, single-line
/// `resolution` / `engines`, and priority-then-lexical key ordering) so an
/// exact match proves pacquet's writer matches pnpm's formatting.
#[test]
fn save_reproduces_pnpm_authored_bytes() {
    let original: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");

    let tmp = tempdir().expect("create tempdir");
    let path = tmp.path().join("pnpm-lock.yaml");
    original.save_to_path(&path, SymlinkedLockfile::Refuse).expect("save lockfile");

    let saved_bytes = std::fs::read_to_string(&path).expect("read saved lockfile");
    // `text_block!` omits the trailing newline; the writer appends one.
    assert_eq!(saved_bytes, format!("{LOCKFILE_YAML}\n"));
}

#[cfg(unix)]
#[test]
fn saved_metadata_describes_the_written_file_not_a_later_replacement() {
    use std::os::unix::fs::MetadataExt as _;

    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    let tmp = tempdir().expect("create tempdir");
    let path = tmp.path().join("pnpm-lock.yaml");

    let written = lockfile
        .save_to_path_with_metadata(&path, SymlinkedLockfile::Refuse)
        .expect("save lockfile")
        .expect("a Unix save reads the metadata from the writing handle");
    let on_disk = std::fs::metadata(&path).expect("stat saved lockfile");
    assert_eq!(
        (written.ino(), written.mtime_nsec(), written.ctime_nsec()),
        (on_disk.ino(), on_disk.mtime_nsec(), on_disk.ctime_nsec()),
    );

    let replacement = tmp.path().join("replacement");
    std::fs::write(&replacement, "lockfileVersion: '9.0'\n").expect("write replacement");
    std::fs::rename(&replacement, &path).expect("replace saved lockfile");
    let replaced = std::fs::metadata(&path).expect("stat replaced lockfile");
    assert_ne!(written.ino(), replaced.ino());
}

#[cfg(unix)]
#[test]
fn skipped_save_reports_the_metadata_of_the_unchanged_file() {
    use std::os::unix::fs::MetadataExt as _;

    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    let tmp = tempdir().expect("create tempdir");
    let path = tmp.path().join("pnpm-lock.yaml");
    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).expect("save lockfile");
    let before = std::fs::metadata(&path).expect("stat saved lockfile");

    let unchanged = lockfile
        .save_to_path_with_metadata(&path, SymlinkedLockfile::Refuse)
        .expect("save unchanged lockfile")
        .expect("the skipped save read the file through a handle");
    assert_eq!((unchanged.ino(), unchanged.mtime_nsec()), (before.ino(), before.mtime_nsec()));
}

#[test]
fn time_survives_a_save_round_trip() {
    let lockfile: Lockfile = serde_saphyr::from_str(&format!("{LOCKFILE_YAML}\n{DIRECT_TIME}"))
        .expect("parse fixture lockfile");

    let tmp = tempdir().expect("create tempdir");
    let path = tmp.path().join("pnpm-lock.yaml");
    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).expect("save lockfile");

    let saved_bytes = std::fs::read_to_string(&path).expect("read saved lockfile");
    assert_eq!(saved_bytes, format!("{LOCKFILE_YAML}\n{DIRECT_TIME}\n"));
}

#[test]
fn time_is_pruned_to_the_importers_direct_dependencies() {
    const TIME_WITH_TRANSITIVE: &str = text_block! {
        ""
        "time:"
        "  object-assign@4.1.1: '2016-06-08T00:00:00.000Z'"
        "  react-dom@17.0.2: '2021-03-22T15:00:00.000Z'"
        "  react@17.0.2: '2021-03-22T14:00:00.000Z'"
        "  typescript@5.1.6: '2023-06-27T18:00:00.000Z'"
    };

    let lockfile: Lockfile =
        serde_saphyr::from_str(&format!("{LOCKFILE_YAML}\n{TIME_WITH_TRANSITIVE}"))
            .expect("parse fixture lockfile");

    let tmp = tempdir().expect("create tempdir");
    let path = tmp.path().join("pnpm-lock.yaml");
    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).expect("save lockfile");

    let saved_bytes = std::fs::read_to_string(&path).expect("read saved lockfile");
    assert_eq!(saved_bytes, format!("{LOCKFILE_YAML}\n{DIRECT_TIME}\n"));
}

/// The `time:` section of [`LOCKFILE_YAML`] once pruned: one entry per
/// direct dependency, with `react-dom`'s peer suffix stripped.
const DIRECT_TIME: &str = text_block! {
    ""
    "time:"
    "  react-dom@17.0.2: '2021-03-22T15:00:00.000Z'"
    "  react@17.0.2: '2021-03-22T14:00:00.000Z'"
    "  typescript@5.1.6: '2023-06-27T18:00:00.000Z'"
};

#[test]
fn workspace_lockfile_with_link_dep_round_trips() {
    const WORKSPACE_YAML: &str = text_block! {
        "lockfileVersion: '9.0'"
        ""
        "settings:"
        "  autoInstallPeers: true"
        "  excludeLinksFromLockfile: false"
        ""
        "importers:"
        ""
        "  packages/shared:"
        "    dependencies:"
        "      react:"
        "        specifier: ^17.0.2"
        "        version: 17.0.2"
        ""
        "  packages/web:"
        "    dependencies:"
        "      shared:"
        "        specifier: workspace:*"
        "        version: link:../shared"
        "      react:"
        "        specifier: ^17.0.2"
        "        version: 17.0.2"
        ""
        "packages:"
        ""
        "  react@17.0.2:"
        "    resolution: {integrity: sha512-TIE61hcgbI/SlJh/0c1sT1SZbBlpg7WiZcs65WPJhoIZQPhH1SCpcGA7LgrVXT15lwN3HV4GQM/MJ9aKEn3Qfg==}"
        "    engines: {node: '>=0.10.0'}"
        ""
        "snapshots:"
        ""
        "  react@17.0.2: {}"
    };

    let original: Lockfile =
        serde_saphyr::from_str(WORKSPACE_YAML).expect("parse workspace lockfile");
    assert_eq!(original.importers.len(), 2);

    let web = original.importers.get("packages/web").expect("web importer present");
    let shared_dep = web.dependencies
        .as_ref()
        .unwrap()
        .iter()
        .find(|(name, _)| name.to_string() == "shared")
        .map(|(_, spec)| spec)
        .expect("shared dep present");
    assert_eq!(shared_dep.version.as_link_target(), Some("../shared"));

    let tmp = tempdir().expect("create tempdir");
    let path = tmp.path().join("pnpm-lock.yaml");
    original.save_to_path(&path, SymlinkedLockfile::Refuse).expect("save lockfile");
    let saved = std::fs::read_to_string(&path).expect("read saved");
    assert!(
        saved.contains("version: link:../shared"),
        "expected `link:` to survive serialization:\n{saved}",
    );
    let reparsed: Lockfile = serde_saphyr::from_str(&saved).expect("reparse");
    assert_eq!(original, reparsed);
}

#[test]
fn patched_dependencies_block_round_trips_and_renders_in_order() {
    const PATCHED_YAML: &str = text_block! {
        "lockfileVersion: '9.0'"
        ""
        "settings:"
        "  autoInstallPeers: true"
        "  excludeLinksFromLockfile: false"
        ""
        "patchedDependencies:"
        "  graceful-fs@4.2.11: 68ebc232025360cb3dcd3081f4067f4e9fc022ab6b6f71a3230e86c7a5b337d1"
        ""
        "importers:"
        ""
        "  .:"
        "    dependencies:"
        "      react:"
        "        specifier: ^17.0.2"
        "        version: 17.0.2"
        ""
        "snapshots:"
        ""
        "  react@17.0.2: {}"
    };

    let original: Lockfile = serde_saphyr::from_str(PATCHED_YAML).expect("parse fixture lockfile");
    let patched = original.patched_dependencies.as_ref().expect("patchedDependencies parsed");
    assert_eq!(
        patched.get("graceful-fs@4.2.11").map(String::as_str),
        Some("68ebc232025360cb3dcd3081f4067f4e9fc022ab6b6f71a3230e86c7a5b337d1"),
    );

    let tmp = tempdir().expect("create tempdir");
    let path = tmp.path().join("pnpm-lock.yaml");
    original.save_to_path(&path, SymlinkedLockfile::Refuse).expect("save lockfile");
    let saved = std::fs::read_to_string(&path).expect("read saved lockfile");
    assert_eq!(saved, format!("{PATCHED_YAML}\n"));
}

#[test]
fn peers_suffix_max_length_omitted_from_settings_when_unset() {
    use crate::LockfileSettings;

    let lockfile = Lockfile {
        lockfile_version: crate::LockfileVersion::<9>::try_from(crate::ComVer::new(9, 0))
            .expect("v9 is compatible with major=9"),
        settings: Some(LockfileSettings {
            auto_install_peers: true,
            dedupe_peers: None,
            exclude_links_from_lockfile: false,
            add_missing_peer_types: None,
            project_scoped_optional_peers: None,
            inject_workspace_packages: false,
            peers_suffix_max_length: None,
            integrity_target: None,
            resolve_platforms: None,
            resolution: crate::ResolutionSettings::default(),
        }),
        catalogs: None,
        overrides: None,
        package_extensions_checksum: None,
        pnpmfile_checksum: None,
        ignored_optional_dependencies: None,
        patched_dependencies: None,
        importers: std::collections::HashMap::default(),
        packages: None,
        snapshots: None,
        time: None,
        extra: crate::LockfileExtra::default(),
    };

    let tmp = tempdir().expect("create tempdir");
    let path = tmp.path().join("pnpm-lock.yaml");
    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).expect("save lockfile");
    let saved = std::fs::read_to_string(&path).expect("read saved lockfile");

    assert!(
        !saved.contains("peersSuffixMaxLength"),
        "default peersSuffixMaxLength must be omitted from serialized lockfile:\n{saved}",
    );
}

#[test]
fn peers_suffix_max_length_serialized_when_set() {
    use crate::LockfileSettings;

    let lockfile = Lockfile {
        lockfile_version: crate::LockfileVersion::<9>::try_from(crate::ComVer::new(9, 0))
            .expect("v9 is compatible with major=9"),
        settings: Some(LockfileSettings {
            auto_install_peers: true,
            dedupe_peers: None,
            exclude_links_from_lockfile: false,
            add_missing_peer_types: None,
            project_scoped_optional_peers: None,
            inject_workspace_packages: false,
            peers_suffix_max_length: Some(10),
            integrity_target: None,
            resolve_platforms: None,
            resolution: crate::ResolutionSettings::default(),
        }),
        catalogs: None,
        overrides: None,
        package_extensions_checksum: None,
        pnpmfile_checksum: None,
        ignored_optional_dependencies: None,
        patched_dependencies: None,
        importers: std::collections::HashMap::default(),
        packages: None,
        snapshots: None,
        time: None,
        extra: crate::LockfileExtra::default(),
    };

    let tmp = tempdir().expect("create tempdir");
    let path = tmp.path().join("pnpm-lock.yaml");
    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).expect("save lockfile");
    let saved = std::fs::read_to_string(&path).expect("read saved lockfile");

    assert!(
        saved.contains("peersSuffixMaxLength: 10"),
        "non-default peersSuffixMaxLength must be serialized:\n{saved}",
    );

    let reparsed: Lockfile = serde_saphyr::from_str(&saved).expect("reparse lockfile");
    assert_eq!(reparsed.settings.expect("settings present").peers_suffix_max_length, Some(10));
}

#[test]
fn save_fails_with_wrapped_io_error_when_path_is_invalid() {
    let empty_lockfile: Lockfile =
        serde_saphyr::from_str("lockfileVersion: '9.0'\n").expect("parse minimal lockfile");

    // Attempt to write under a non-existent directory; fs::write returns NotFound.
    let tmp = tempdir().expect("create tempdir");
    let bad_path = tmp
        .path()
        .join("missing-dir")
        .join("pnpm-lock.yaml");
    let err =
        empty_lockfile.save_to_path(&bad_path, SymlinkedLockfile::Refuse).expect_err("should fail");
    assert!(
        matches!(err, SaveLockfileError::WriteFile(_)),
        "expected SaveLockfileError::WriteFile(_), got: {err:?}",
    );
}

#[test]
fn write_current_round_trips_through_read_current() {
    let original: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");

    let tmp = tempdir().expect("create tempdir");
    let virtual_store_dir = tmp
        .path()
        .join("node_modules")
        .join(".pacquet");

    original.save_current_to_install_state_dir(&virtual_store_dir).expect("write current lockfile");

    let lock_path = virtual_store_dir.join(Lockfile::CURRENT_FILE_NAME);
    assert!(lock_path.exists(), "lock.yaml should be created");

    let loaded = Lockfile::load_current_from_install_state_dir(&virtual_store_dir)
        .expect("read current lockfile")
        .expect("current lockfile should be present");

    assert_eq!(original, loaded);
}

#[test]
fn read_current_returns_none_when_file_missing() {
    let tmp = tempdir().expect("create tempdir");
    let virtual_store_dir = tmp
        .path()
        .join("node_modules")
        .join(".pacquet");

    let result = Lockfile::load_current_from_install_state_dir(&virtual_store_dir)
        .expect("missing file should not error");
    assert!(result.is_none(), "expected None for missing lock.yaml, got: {result:?}");
}

#[test]
fn write_current_deletes_file_when_lockfile_is_empty() {
    let tmp = tempdir().expect("create tempdir");
    let virtual_store_dir = tmp
        .path()
        .join("node_modules")
        .join(".pacquet");
    std::fs::create_dir_all(&virtual_store_dir).unwrap();
    let lock_path = virtual_store_dir.join(Lockfile::CURRENT_FILE_NAME);

    // Pre-seed the file so we can observe the delete.
    std::fs::write(&lock_path, "stale: true\n").unwrap();
    assert!(lock_path.exists());

    let empty: Lockfile =
        serde_saphyr::from_str("lockfileVersion: '9.0'\n").expect("parse empty lockfile");
    assert!(empty.is_empty(), "fixture should be considered empty");

    empty
        .save_current_to_install_state_dir(&virtual_store_dir)
        .expect("write should succeed for empty lockfile");

    assert!(!lock_path.exists(), "lock.yaml should be removed for empty lockfile");
}

#[test]
fn write_current_is_a_noop_for_empty_lockfile_with_no_existing_file() {
    let tmp = tempdir().expect("create tempdir");
    let virtual_store_dir = tmp
        .path()
        .join("node_modules")
        .join(".pacquet");

    let empty: Lockfile =
        serde_saphyr::from_str("lockfileVersion: '9.0'\n").expect("parse empty lockfile");
    empty
        .save_current_to_install_state_dir(&virtual_store_dir)
        .expect("write should succeed when target is missing");
    assert!(!virtual_store_dir.join(Lockfile::CURRENT_FILE_NAME).exists());
}

#[test]
fn write_current_surfaces_create_dir_error_when_parent_is_a_file() {
    let tmp = tempdir().expect("create tempdir");
    // Make `tmp/blocker` a regular file, then ask to write the
    // lockfile under `tmp/blocker/.pacquet`. `create_dir_all` will
    // fail with `NotADirectory` (or `AlreadyExists` on some
    // platforms); either way it must land as `CreateDir`.
    let blocker = tmp.path().join("blocker");
    std::fs::write(&blocker, b"not a dir").expect("seed blocker file");

    let virtual_store_dir = blocker.join(".pacquet");
    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    let err = lockfile
        .save_current_to_install_state_dir(&virtual_store_dir)
        .expect_err("create_dir_all should fail on a regular-file ancestor");
    assert!(
        matches!(err, SaveLockfileError::CreateDir { .. }),
        "expected CreateDir error, got: {err:?}",
    );
}

#[cfg(unix)]
#[test]
fn write_current_surfaces_remove_file_error_when_target_is_a_directory() {
    let tmp = tempdir().expect("create tempdir");
    let virtual_store_dir = tmp
        .path()
        .join("node_modules")
        .join(".pacquet");
    std::fs::create_dir_all(&virtual_store_dir).unwrap();
    // Pre-seed `lock.yaml` as a directory rather than a file.
    // `fs::remove_file` rejects this with `IsADirectory` on Unix.
    let dir_at_target = virtual_store_dir.join(Lockfile::CURRENT_FILE_NAME);
    std::fs::create_dir(&dir_at_target).expect("seed directory at lock.yaml path");

    let empty: Lockfile =
        serde_saphyr::from_str("lockfileVersion: '9.0'\n").expect("parse empty lockfile");
    let err = empty
        .save_current_to_install_state_dir(&virtual_store_dir)
        .expect_err("remove_file on a directory should error");
    assert!(
        matches!(err, SaveLockfileError::RemoveFile { .. }),
        "expected RemoveFile error, got: {err:?}",
    );
    // The directory is still there, the failure was reported, not silently swallowed.
    assert!(dir_at_target.is_dir());
}

#[cfg(unix)]
#[test]
fn write_atomic_rename_failure_surfaces_as_rename_file_error() {
    let tmp = tempdir().expect("create tempdir");
    let virtual_store_dir = tmp
        .path()
        .join("node_modules")
        .join(".pacquet");
    std::fs::create_dir_all(&virtual_store_dir).unwrap();
    // Plant a *non-empty* directory at the target. `rename` over
    // it must fail on every supported platform.
    let dir_at_target = virtual_store_dir.join(Lockfile::CURRENT_FILE_NAME);
    std::fs::create_dir(&dir_at_target).unwrap();
    std::fs::write(dir_at_target.join("decoy"), b"x").unwrap();

    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    let err = lockfile
        .save_current_to_install_state_dir(&virtual_store_dir)
        .expect_err("rename over a non-empty directory should fail");
    assert!(
        matches!(err, SaveLockfileError::RenameFile { .. }),
        "expected RenameFile error, got: {err:?}",
    );
    // The temp file write_atomic created next to the target must
    // not have been left behind.
    let leftovers: Vec<_> = std::fs::read_dir(&virtual_store_dir)
        .unwrap()
        .map(Result::unwrap)
        .map(|value| value.file_name())
        .filter(|name| {
            let name_str = name.to_string_lossy();
            name_str != Lockfile::CURRENT_FILE_NAME
        })
        .collect();
    assert!(leftovers.is_empty(), "temp file should have been cleaned up, found: {leftovers:?}");
}

#[test]
fn save_leaves_an_unchanged_lockfile_untouched() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).unwrap();
    let mtime_before = std::fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap();

    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).unwrap();

    let mtime_after = std::fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(mtime_before, mtime_after, "an unchanged lockfile must not be rewritten");
}

#[test]
fn save_leaves_an_unchanged_crlf_lockfile_untouched() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).unwrap();
    let crlf_content = std::fs::read_to_string(&path).unwrap().replace('\n', "\r\n");
    std::fs::write(&path, &crlf_content).unwrap();
    let mtime_before = std::fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap();

    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).unwrap();

    assert_eq!(std::fs::read_to_string(&path).unwrap(), crlf_content);
    assert_eq!(
        std::fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap(),
        mtime_before,
    );
}

#[test]
fn save_leaves_an_unchanged_lockfile_with_env_document_untouched() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).unwrap();
    let main_doc = std::fs::read_to_string(&path).unwrap();
    let env_doc = "---\nlockfileVersion: '9.0'\nimporters:\n  .:\n    configDependencies: {}\npackages: {}\nsnapshots: {}\n---\n";
    std::fs::write(&path, format!("{env_doc}{main_doc}")).unwrap();
    let mtime_before = std::fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap();

    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).unwrap();

    let mtime_after = std::fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(mtime_before, mtime_after, "re-prepending the same env document must not rewrite");
}

#[cfg(unix)]
#[test]
fn save_refuses_symlinked_lockfile_without_touching_target() {
    let dir = tempdir().unwrap();
    let victim = dir.path().join("victim-file");
    std::fs::write(&victim, "victim content").unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    std::os::unix::fs::symlink(&victim, &path).unwrap();

    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    let error = lockfile
        .save_to_path(&path, SymlinkedLockfile::Refuse)
        .expect_err("a symlinked lockfile must not be written");

    assert!(error.to_string().contains("symlinked lockfile"), "unexpected error: {error:?}");
    assert!(
        std::fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink(),
    );
    assert_eq!(
        std::fs::read_to_string(&victim).unwrap(),
        "victim content",
        "the symlink target must not be clobbered",
    );
}

/// Saves through `work/pnpm-lock.yaml` -> `staging/pnpm-lock.yaml` ->
/// `source/pnpm-lock.yaml`, the first link relative, and returns the target.
fn save_through_a_symlink_chain(
    symlink: impl Fn(&Path, &Path) -> std::io::Result<()>,
    prepare_target: impl FnOnce(&Path),
) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempdir().unwrap();
    let source = dir.path().join("source");
    let staging = dir.path().join("staging");
    let work = dir.path().join("work");
    for dir in [&source, &staging, &work] {
        std::fs::create_dir(dir).unwrap();
    }
    let target = source.join(Lockfile::FILE_NAME);
    std::fs::write(&target, "lockfileVersion: '9.0'\n").unwrap();
    prepare_target(&target);
    symlink(&target, &staging.join(Lockfile::FILE_NAME)).unwrap();
    let path = work.join(Lockfile::FILE_NAME);
    symlink(&Path::new("..").join("staging").join(Lockfile::FILE_NAME), &path).unwrap();

    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    let allowed_dirs = [source.clone()];
    lockfile
        .save_to_path(&path, SymlinkedLockfile::WriteThrough { allowed_dirs: &allowed_dirs })
        .unwrap();

    assert_eq!(std::fs::read_to_string(&target).unwrap(), lockfile.to_yaml_string().unwrap());
    for link in [&path, &staging.join(Lockfile::FILE_NAME)] {
        assert!(std::fs::symlink_metadata(link).unwrap().is_symlink(), "{link:?}");
    }
    for dir in [&source, &staging, &work] {
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1, "stray temp file in {dir:?}");
    }
    (dir, target)
}

#[cfg(unix)]
#[test]
fn save_writes_through_a_symlink_chain_when_allowed() {
    use std::os::unix::fs::PermissionsExt;

    let (_dir, target) = save_through_a_symlink_chain(
        |original, link| std::os::unix::fs::symlink(original, link),
        |target| {
            std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o640)).unwrap();
        },
    );

    assert_eq!(
        std::fs::metadata(&target)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o640,
    );
}

#[cfg(windows)]
#[test]
fn save_writes_through_a_symlink_chain_when_allowed() {
    save_through_a_symlink_chain(
        |original, link| std::os::windows::fs::symlink_file(original, link),
        |_| {},
    );
}

/// `work/pnpm-lock.yaml` links to `allowed/pnpm-lock.yaml`, which links on
/// to `outside/pnpm-lock.yaml`.
#[cfg(unix)]
#[test]
fn save_refuses_a_link_chain_that_leaves_the_allowed_dirs() {
    let dir = tempdir().unwrap();
    let [allowed, outside, work] = ["allowed", "outside", "work"].map(|name| dir.path().join(name));
    for dir in [&allowed, &outside, &work] {
        std::fs::create_dir(dir).unwrap();
    }
    let victim = outside.join(Lockfile::FILE_NAME);
    std::fs::write(&victim, "victim content").unwrap();
    std::os::unix::fs::symlink(&victim, allowed.join(Lockfile::FILE_NAME)).unwrap();
    let path = work.join(Lockfile::FILE_NAME);
    std::os::unix::fs::symlink(allowed.join(Lockfile::FILE_NAME), &path).unwrap();

    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    let allowed_dirs = [allowed];
    let error = lockfile
        .save_to_path(&path, SymlinkedLockfile::WriteThrough { allowed_dirs: &allowed_dirs })
        .expect_err("a target outside the allowed directories must not be written");

    dbg!(&error);
    assert!(error.to_string().contains("outside the directories"));
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "victim content");
    assert!(std::fs::symlink_metadata(&path).unwrap().is_symlink());
}

/// `src-evil` shares a name prefix with the allowed `src`, but is not inside it.
#[cfg(unix)]
#[test]
fn save_refuses_a_target_in_a_sibling_sharing_the_allowed_dir_prefix() {
    let dir = tempdir().unwrap();
    let [allowed, sibling] = ["src", "src-evil"].map(|name| dir.path().join(name));
    for dir in [&allowed, &sibling] {
        std::fs::create_dir(dir).unwrap();
    }
    let victim = sibling.join(Lockfile::FILE_NAME);
    std::fs::write(&victim, "victim content").unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    std::os::unix::fs::symlink(&victim, &path).unwrap();

    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    let allowed_dirs = [allowed];
    let error = lockfile
        .save_to_path(&path, SymlinkedLockfile::WriteThrough { allowed_dirs: &allowed_dirs })
        .expect_err("a sibling sharing the name prefix is outside the allowed directory");

    dbg!(&error);
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "victim content");
}

/// The allowed directory is named through `alias`, a link to `source`.
#[cfg(unix)]
#[test]
fn save_writes_through_when_the_allowed_dir_is_named_through_a_link() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("source");
    std::fs::create_dir(&source).unwrap();
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&source, &alias).unwrap();
    let target = source.join(Lockfile::FILE_NAME);
    std::fs::write(&target, "lockfileVersion: '9.0'\n").unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    std::os::unix::fs::symlink(&target, &path).unwrap();

    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    let allowed_dirs = [alias];
    lockfile
        .save_to_path(&path, SymlinkedLockfile::WriteThrough { allowed_dirs: &allowed_dirs })
        .unwrap();

    assert_eq!(std::fs::read_to_string(&target).unwrap(), lockfile.to_yaml_string().unwrap());
}

#[cfg(unix)]
#[test]
fn save_through_a_symlink_cycle_fails() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    let other = dir.path().join("other.yaml");
    std::os::unix::fs::symlink(&other, &path).unwrap();
    std::os::unix::fs::symlink(&path, &other).unwrap();

    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    let allowed_dirs = [dir.path().to_path_buf()];
    let error = lockfile
        .save_to_path(&path, SymlinkedLockfile::WriteThrough { allowed_dirs: &allowed_dirs })
        .expect_err("a symlink cycle has no target to write");

    dbg!(&error);
    assert!(matches!(error, SaveLockfileError::WriteFile(_)));
    assert!(std::fs::symlink_metadata(&path).unwrap().is_symlink());
}

#[cfg(unix)]
#[test]
fn save_accepts_symlinked_lockfile_when_nothing_changes() {
    let dir = tempdir().unwrap();
    let staged = dir.path().join("staged-lockfile.yaml");
    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    lockfile.save_to_path(&staged, SymlinkedLockfile::Refuse).unwrap();
    let target_before = std::fs::read(&staged).unwrap();
    let mtime_before = std::fs::metadata(&staged)
        .unwrap()
        .modified()
        .unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    std::os::unix::fs::symlink(&staged, &path).unwrap();

    lockfile
        .save_to_path(&path, SymlinkedLockfile::Refuse)
        .expect("an unchanged lockfile must not trip the symlink guard");

    assert!(
        std::fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink(),
    );
    assert_eq!(std::fs::read(&staged).unwrap(), target_before);
    assert_eq!(
        std::fs::metadata(&staged)
            .unwrap()
            .modified()
            .unwrap(),
        mtime_before,
    );
}

#[cfg(unix)]
#[test]
fn save_accepts_unchanged_crlf_symlinked_lockfile() {
    let dir = tempdir().unwrap();
    let staged = dir.path().join("staged-lockfile.yaml");
    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    lockfile.save_to_path(&staged, SymlinkedLockfile::Refuse).unwrap();
    let crlf_content = std::fs::read_to_string(&staged).unwrap().replace('\n', "\r\n");
    std::fs::write(&staged, &crlf_content).unwrap();
    let mtime_before = std::fs::metadata(&staged)
        .unwrap()
        .modified()
        .unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    std::os::unix::fs::symlink(&staged, &path).unwrap();

    lockfile
        .save_to_path(&path, SymlinkedLockfile::Refuse)
        .expect("an unchanged CRLF lockfile must not trip the symlink guard");

    assert_eq!(std::fs::read_to_string(&staged).unwrap(), crlf_content);
    assert_eq!(
        std::fs::metadata(&staged)
            .unwrap()
            .modified()
            .unwrap(),
        mtime_before,
    );
}

#[cfg(unix)]
#[test]
fn save_preserves_the_lockfile_permission_mode() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempdir().unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    let mut lockfile: Lockfile =
        serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");
    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();

    // Re-save changed content so the write actually happens.
    lockfile.packages = None;
    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).unwrap();

    let mode = std::fs::metadata(&path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o640, "an atomic replace must carry the target's mode across");
}

#[test]
fn save_leaves_no_temp_file_behind() {
    let dir = tempdir().unwrap();
    let path = dir.path().join(Lockfile::FILE_NAME);
    let lockfile: Lockfile = serde_saphyr::from_str(LOCKFILE_YAML).expect("parse fixture lockfile");

    lockfile.save_to_path(&path, SymlinkedLockfile::Refuse).unwrap();

    let leftovers: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(Result::unwrap)
        .map(|value| value.file_name())
        .filter(|name| name.to_string_lossy() != Lockfile::FILE_NAME)
        .collect();
    assert!(leftovers.is_empty(), "temp file should not be left behind, found: {leftovers:?}");
}

/// A tool that drives pnpm programmatically records its own state in a
/// top-level block beside pnpm's; a load/save round trip must not delete
/// it. The block is emitted after every key pnpm defines.
#[test]
fn foreign_top_level_keys_survive_a_round_trip() {
    let source = "lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      is-odd:\n        specifier: 3.0.1\n        version: 3.0.1\n\nbit:\n  depsRequiringBuild:\n    - esbuild@0.25.0\n";

    let lockfile = Lockfile::parse(source, Path::new("pnpm-lock.yaml"))
        .expect("parse lockfile")
        .expect("lockfile is not empty");

    assert_eq!(
        lockfile.extra.get("bit"),
        Some(&serde_json::json!({ "depsRequiringBuild": ["esbuild@0.25.0"] })),
    );

    let saved = lockfile.to_yaml_string().expect("serialize lockfile");
    assert!(saved.contains("bit:"), "saved: {saved}");
    assert!(saved.contains("esbuild@0.25.0"), "saved: {saved}");
    let importers_at = saved.find("importers:").expect("importers survive the round trip");
    let foreign_at = saved.find("bit:").expect("the foreign block survives the round trip");
    assert!(importers_at < foreign_at, "the foreign block belongs after pnpm's own keys:\n{saved}");
}

/// The parallel map lowering `serialize_yaml::to_string` uses for
/// workspace-scale maps must render byte-identically to the plain
/// serial lowering (which still runs when no stash is active, as in
/// the direct `serde_json::to_value` below).
#[test]
fn parallel_map_lowering_matches_serial_lowering() {
    use std::fmt::Write as _;
    let mut yaml = String::from("lockfileVersion: '9.0'\nimporters:\n");
    for index in 0..200 {
        writeln!(
            yaml,
            "  packages/pkg-{index:03}:\n    dependencies:\n      '@scope/dep-{index:03}':\n        specifier: workspace:*\n        version: link:../dep-{index:03}",
        )
        .expect("write to a string");
    }
    yaml.push_str("snapshots:\n");
    for index in 0..200 {
        writeln!(yaml, "  'pkg-{index:03}@1.0.{index}': {{}}").expect("write to a string");
    }
    yaml.push_str("packages:\n");
    for index in 0..200 {
        writeln!(
            yaml,
            "  'pkg-{index:03}@1.0.{index}':\n    resolution: {{integrity: sha512-{index:A>88}}}",
        )
        .expect("write to a string");
    }
    // A marker-shaped decoy planted as ordinary lockfile data: it must
    // come out exactly as it went in, and be the only marker-prefixed
    // string in the output.
    let decoy = "\u{f8ff}pacquet-lowered-map:12345:0";
    writeln!(
        yaml,
        "  'decoy@1.0.0':\n    resolution: {{integrity: sha512-{:A>88}}}\n    version: '{decoy}'",
        0,
    )
    .expect("write to a string");
    let lockfile = Lockfile::parse(&yaml, Path::new("pnpm-lock.yaml"))
        .expect("parse the synthetic lockfile")
        .expect("non-empty lockfile");

    let lowered_before =
        crate::serialize_yaml::PARALLEL_LOWERINGS.load(std::sync::atomic::Ordering::Relaxed);
    let via_to_string = lockfile.to_yaml_string().expect("serialize via to_string");
    let lowered =
        crate::serialize_yaml::PARALLEL_LOWERINGS.load(std::sync::atomic::Ordering::Relaxed)
            - lowered_before;
    let mut plain = serde_json::to_value(&lockfile).expect("serialize serially");
    crate::prune_time(&mut plain);
    let via_serial = crate::yaml_emit::to_string(plain);

    assert_eq!(via_to_string, via_serial);
    assert!(
        lowered >= 3,
        "importers, packages, and snapshots must all take the parallel lowering, got {lowered}",
    );
    assert_eq!(
        via_to_string.matches('\u{f8ff}').count(),
        via_to_string.matches(decoy).count(),
        "every marker-prefixed character must belong to a planted decoy",
    );
    assert!(via_to_string.contains(decoy), "marker-shaped data must round-trip untouched");
}

/// The interrupt cleanup must see the temp file a lockfile save stages
/// ([pnpm/pnpm#1418](https://github.com/pnpm/pnpm/issues/1418)). Running
/// the cleanup mid-write stands in for the signal, whose delivery
/// `pnpm-fs`'s own cross-process test covers: the unlinked temp file then
/// fails the rename that would have published it.
///
/// A save that publishes before the cleanup runs lost the race rather than
/// proving anything, so it is retried. Without the registration every save
/// publishes and the test fails.
#[cfg(unix)]
#[test]
fn interrupt_cleanup_unlinks_the_staged_lockfile() {
    const ATTEMPTS: usize = 10;
    for _ in 0..ATTEMPTS {
        let dir = tempdir().expect("create tempdir");
        let target = dir.path().join(Lockfile::FILE_NAME);
        let writer = std::thread::spawn({
            let target = target.clone();
            move || super::write_atomic(&target, &vec![b'x'; 64 * 1024 * 1024])
        });

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !has_staged_temp_file(dir.path()) && !writer.is_finished() {
            assert!(std::time::Instant::now() < deadline, "the save staged no temp file in 30s");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        pnpm_fs::remove_pending_temp_files();

        let result = writer.join().expect("join the writer");
        if result.is_ok() {
            continue;
        }
        assert!(
            matches!(result, Err(SaveLockfileError::RenameFile { .. })),
            "the cleanup should have unlinked the staged temp file, got: {result:?}",
        );
        assert!(!target.exists(), "nothing should have been published");
        assert!(!has_staged_temp_file(dir.path()), "the temp file should be gone");
        return;
    }
    panic!("every one of {ATTEMPTS} saves published despite the cleanup running mid-write");
}

#[cfg(unix)]
fn has_staged_temp_file(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .expect("list the project directory")
        .filter_map(Result::ok)
        .any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
                && entry
                    .metadata()
                    .is_ok_and(|metadata| metadata.len() > 0)
        })
}

/// A lockfile an `afterAllResolved` hook returns is a document in today's
/// shape; under the next format's version it is written in the next
/// format, and under today's as it is.
#[test]
fn a_hook_lockfile_is_written_in_the_format_its_version_names() {
    let document = serde_json::json!({
        "lockfileVersion": "13.0",
        "importers": { ".": { "dependencies": { "foo": { "specifier": "1.0.0", "version": "1.0.0" } } } },
        "packages": { "foo@1.0.0": { "resolution": { "integrity": "sha512-AAAA" } } },
        "snapshots": { "foo@1.0.0": {} },
    });
    let next = crate::render_hook_lockfile(&document).expect("render the next format");
    assert!(next.starts_with("{\n\t\"lockfileVersion\": \"13.0\",\n"), "{next}");
    assert!(!next.contains("snapshots"), "{next}");

    let mut today = document;
    today["lockfileVersion"] = serde_json::json!("9.0");
    let yaml = crate::render_hook_lockfile(&today).expect("render today's format");
    assert!(yaml.starts_with("lockfileVersion: '9.0'\n"), "{yaml}");
    assert!(yaml.contains("\nsnapshots:\n"), "{yaml}");
}
