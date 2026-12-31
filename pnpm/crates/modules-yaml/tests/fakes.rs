//! Manifest I/O tests with injected filesystem errors.

use pipe_trait::Pipe;
use pnpm_modules_yaml::{
    DepPath,
    FsCreateDirAll,
    FsReadToString,
    FsWrite,
    Modules,
    read_modules_manifest,
    write_modules_manifest,
};
use pretty_assertions::assert_eq;
use std::path::Path;

/// `read_modules_manifest` should map a non-`NotFound` I/O error from
/// `read_to_string` to `ReadModulesError::ReadFile`.
#[test]
fn read_propagates_non_not_found_io_error() {
    use std::io;

    struct FailingRead;
    impl FsReadToString for FailingRead {
        fn read_to_string(_: &Path) -> io::Result<String> {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "mocked"))
        }
    }

    let err = "/dev/null/unused"
        .pipe(Path::new)
        .pipe(read_modules_manifest::<FailingRead>)
        .expect_err("expected error");
    eprintln!("error: {err}");
    assert!(matches!(err, pnpm_modules_yaml::ReadModulesError::ReadFile { .. }));
}

#[test]
fn malformed_manifest_requires_rebuild() {
    use std::io;

    struct BadYamlContent;
    impl FsReadToString for BadYamlContent {
        fn read_to_string(_: &Path) -> io::Result<String> {
            Ok("{ this is not valid yaml or json".to_string())
        }
    }

    let error = read_modules_manifest::<BadYamlContent>(Path::new("/dev/null/unused")).unwrap_err();
    assert!(matches!(error, pnpm_modules_yaml::ReadModulesError::Recreate { .. }));
}

/// A JSON document that parses to `null` should yield `Ok(None)`.
#[test]
fn read_returns_none_for_null_document() {
    use std::io;

    struct NullDocContent;
    impl FsReadToString for NullDocContent {
        fn read_to_string(_: &Path) -> io::Result<String> {
            Ok("null\n".to_string())
        }
    }

    let result = "/dev/null/unused"
        .pipe(Path::new)
        .pipe(read_modules_manifest::<NullDocContent>)
        .expect("read manifest");
    assert_eq!(result, None);
}

/// `write_modules_manifest` should map a `create_dir_all` failure to
/// `WriteModulesError::CreateDir`. The fake still has to implement
/// `FsWrite` because the function bound includes it, but the body asserts
/// that `write` is never reached on this code path.
#[test]
fn write_propagates_create_dir_error() {
    use std::io;

    struct FailingMkdir;
    impl FsCreateDirAll for FailingMkdir {
        fn create_dir_all(_: &Path) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "mocked"))
        }
    }
    impl FsWrite for FailingMkdir {
        fn write(_: &Path, _: &[u8]) -> io::Result<()> {
            unreachable!("write must not be called when create_dir_all fails");
        }
    }

    let modules_dir = Path::new("/dev/null/unused");
    let err = write_modules_manifest::<FailingMkdir>(modules_dir, Modules::default())
        .expect_err("expected error");
    eprintln!("error: {err}");
    assert!(matches!(err, pnpm_modules_yaml::WriteModulesError::CreateDir { .. }));
}

/// `write_modules_manifest` should map a `write` failure to
/// `WriteModulesError::WriteFile` after `create_dir_all` succeeds.
#[test]
fn write_propagates_write_error() {
    use std::io;

    struct FailingWrite;
    impl FsCreateDirAll for FailingWrite {
        fn create_dir_all(_: &Path) -> io::Result<()> {
            Ok(())
        }
    }
    impl FsWrite for FailingWrite {
        fn write(_: &Path, _: &[u8]) -> io::Result<()> {
            Err(io::Error::other("mocked write failure"))
        }
    }

    let modules_dir = Path::new("/dev/null/unused");
    let err = write_modules_manifest::<FailingWrite>(modules_dir, Modules::default())
        .expect_err("expected error");
    eprintln!("error: {err}");
    assert!(matches!(err, pnpm_modules_yaml::WriteModulesError::WriteFile { .. }));
}

#[test]
fn read_reports_an_incompatible_layout_version_as_no_layout() {
    use std::io;

    struct LegacyVersion;
    impl FsReadToString for LegacyVersion {
        fn read_to_string(_: &Path) -> io::Result<String> {
            Ok(r#"{"layoutVersion":5,"prunedAt":"Thu, 01 Jan 1970 00:00:00 GMT"}"#.to_string())
        }
    }

    let manifest = "/dev/null/unused"
        .pipe(Path::new)
        .pipe(read_modules_manifest::<LegacyVersion>)
        .expect("read manifest")
        .expect("manifest exists");
    assert_eq!(manifest.layout_version, None);
}

/// `ignoredBuilds` deserializes into an [`IndexSet`]: the on-disk array
/// is normalized into a set. Duplicates are dropped, and insertion order
/// is preserved so a write-after-read round-trip leaves the on-disk
/// array byte-stable against a pnpm-written manifest.
///
/// [`IndexSet`]: indexmap::IndexSet
#[test]
fn ignored_builds_dedups_and_preserves_insertion_order() {
    use std::io;

    struct DupIgnored;
    impl FsReadToString for DupIgnored {
        fn read_to_string(_: &Path) -> io::Result<String> {
            Ok(r#"{"layoutVersion":6,"ignoredBuilds":["/b@1","/a@1","/b@1","/c@1","/a@1"]}"#
                .to_string())
        }
    }

    let manifest = "/dev/null/unused"
        .pipe(Path::new)
        .pipe(read_modules_manifest::<DupIgnored>)
        .expect("read manifest")
        .expect("manifest exists");
    let ignored: Vec<&str> = manifest.ignored_builds
        .as_ref()
        .expect("ignored_builds present")
        .iter()
        .map(DepPath::as_str)
        .collect();
    assert_eq!(ignored, ["/b@1", "/a@1", "/c@1"]);
}
