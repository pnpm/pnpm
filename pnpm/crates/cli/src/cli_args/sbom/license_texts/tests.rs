use super::{
    LicenseText,
    is_license_file_name,
    read_license_texts,
};
use crate::cli_args::license_file::MAX_LICENSE_FILE_SIZE;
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

    let mut budget = MAX_LICENSE_FILE_SIZE;
    let texts = read_license_texts(dir, &mut budget);
    dbg!(&texts);
    assert_eq!(
        texts,
        [
            LicenseText { name: "COPYING".into(), content: "copying text".into() },
            LicenseText { name: "LICENSE".into(), content: "mit text".into() },
            LicenseText { name: "licence.txt".into(), content: "french text".into() },
        ],
    );
    assert_eq!(
        budget,
        MAX_LICENSE_FILE_SIZE - "copying text".len() - "mit text".len() - "french text".len(),
    );
}

#[test]
fn license_texts_skip_files_that_are_not_text() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    std::fs::write(tmp.path().join("LICENSE"), [0xFF, 0xFE]).expect("write non-UTF-8 LICENSE");

    let mut budget = MAX_LICENSE_FILE_SIZE;
    assert!(read_license_texts(tmp.path(), &mut budget).is_empty());
}

#[test]
fn license_texts_skip_blank_files() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    std::fs::write(tmp.path().join("LICENSE"), " \n").expect("write blank LICENSE");

    let mut budget = MAX_LICENSE_FILE_SIZE;
    assert!(read_license_texts(tmp.path(), &mut budget).is_empty());
}

#[test]
fn license_texts_skip_oversized_files_and_respect_budget() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let dir = tmp.path();
    std::fs::write(dir.join("LICENSE-huge"), vec![b'a'; MAX_LICENSE_FILE_SIZE + 1])
        .expect("write oversized LICENSE");
    std::fs::write(dir.join("LICENSE-small"), "ok").expect("write LICENSE-small");

    let mut budget = MAX_LICENSE_FILE_SIZE * 2;
    let texts = read_license_texts(dir, &mut budget);
    dbg!(&texts);
    assert_eq!(texts, [LicenseText { name: "LICENSE-small".into(), content: "ok".into() }]);

    let mut tiny_budget = 1;
    assert!(read_license_texts(dir, &mut tiny_budget).is_empty());
}

#[cfg(unix)]
#[test]
fn license_texts_skip_symlinks_and_fifos() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let outside = tempfile::TempDir::new().expect("create outside dir");
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "secret text").expect("write secret");
    std::os::unix::fs::symlink(&secret, tmp.path().join("LICENSE")).expect("create symlink");
    let fifo = tmp.path().join("COPYING");
    pnpm_ffi_fs::create_fifo(&fifo, pnpm_ffi_fs::FileMode::from_mode(0o644))
        .expect("create COPYING FIFO");

    let mut budget = MAX_LICENSE_FILE_SIZE;
    assert!(read_license_texts(tmp.path(), &mut budget).is_empty());
}

#[test]
fn license_texts_of_a_missing_directory_are_empty() {
    let tmp = tempfile::TempDir::new().expect("create temp dir");
    let mut budget = MAX_LICENSE_FILE_SIZE;
    assert!(read_license_texts(&tmp.path().join("missing"), &mut budget).is_empty());
}

#[test]
fn license_file_names_match_the_license_licence_and_copying_prefixes() {
    for name in [
        "LICENSE",
        "LICENSE.md",
        "licence",
        "Licence.txt",
        "COPYING",
        "copying.lib",
        "LICENSE.txt",
        "LICENSE.MIT",
    ] {
        assert!(is_license_file_name(OsStr::new(name)), "{name}");
    }
    for name in [
        "README.md",
        "package.json",
        "CHANGELOG.md",
        "notice.txt",
        "license.js",
        "LICENSE.d.ts",
        "licenses.json",
        "license-checker.py",
        "license.sh",
        "License.vue",
        "License.svelte",
        "license-checker.coffee",
        "licenses.yml",
    ] {
        assert!(!is_license_file_name(OsStr::new(name)), "{name}");
    }
}
