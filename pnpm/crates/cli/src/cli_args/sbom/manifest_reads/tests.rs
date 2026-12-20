use super::{
    is_license_file_name,
    read_license_texts,
};
use std::ffi::OsStr;

#[test]
fn license_texts_are_read_from_license_named_files_in_name_order() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let dir = tmp.path();
    std::fs::write(dir.join("licence.txt"), "french text").expect("write licence.txt");
    std::fs::write(dir.join("LICENSE"), "mit text").expect("write LICENSE");
    std::fs::write(dir.join("COPYING"), "copying text").expect("write COPYING");
    std::fs::write(dir.join("README.md"), "readme").expect("write README.md");
    std::fs::create_dir(dir.join("licenses")).expect("create licenses dir");

    assert_eq!(read_license_texts(dir), ["copying text", "mit text", "french text"]);
}

#[test]
fn license_texts_skip_files_that_are_not_text() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    std::fs::write(tmp.path().join("LICENSE"), [0xFF, 0xFE]).expect("write non-UTF-8 LICENSE");

    assert!(read_license_texts(tmp.path()).is_empty());
}

#[test]
fn license_texts_of_a_missing_directory_are_empty() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    assert!(read_license_texts(&tmp.path().join("missing")).is_empty());
}

#[test]
fn license_file_names_match_the_license_licence_and_copying_prefixes() {
    for name in ["LICENSE", "LICENSE.md", "licence", "Licence.txt", "COPYING", "copying.lib"] {
        assert!(is_license_file_name(OsStr::new(name)), "{name}");
    }
    for name in ["README.md", "package.json", "CHANGELOG.md", "notice.txt"] {
        assert!(!is_license_file_name(OsStr::new(name)), "{name}");
    }
}
