use super::{
    rewrite_links,
    without_verbatim_prefix,
};
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::Path,
};
use tempfile::tempdir;

#[test]
fn only_absolute_links_into_the_source_are_rewritten() {
    let root = tempdir().expect("temp dir");
    let [source, target, elsewhere] =
        ["source", "target", "elsewhere"].map(|name| root.path().join(name));
    for dir in [source.join("real"), target.join("real"), elsewhere.clone()] {
        fs::create_dir_all(&dir).expect("create dir");
        fs::write(dir.join("origin"), dir.to_str().unwrap()).expect("write origin");
    }
    let link = |name: &str, to: &Path| {
        pnpm_fs::symlink_dir_with_contents(to, to, &source.join(name)).expect("create link");
    };
    link("internal", &source.join("real"));
    link("external", &elsewhere);

    rewrite_links(&source, &source, &target).expect("rewrite links");

    let origin = |name: &str| fs::read_to_string(source.join(name).join("origin")).expect("read");
    assert_eq!(origin("internal"), target.join("real").to_str().unwrap());
    assert_eq!(origin("external"), elsewhere.to_str().unwrap());
}

#[test]
fn verbatim_drive_and_share_paths_compare_in_their_plain_form() {
    for (path, expected) in [
        (r"\\?\C:\store\pkg", r"C:\store\pkg"),
        (r"\\?\UNC\server\share\pkg", r"\\server\share\pkg"),
        (r"\\?\Volume{0}\pkg", r"\\?\Volume{0}\pkg"),
        (r"C:\store", r"C:\store"),
        ("/store", "/store"),
    ] {
        assert_eq!(without_verbatim_prefix(Path::new(path)), Path::new(expected));
    }
}
