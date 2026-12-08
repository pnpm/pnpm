use super::remove_legacy_node_installs;
use std::collections::HashSet;
#[cfg(unix)]
use std::fs;

#[cfg(unix)]
#[test]
fn a_dangling_current_link_that_matches_no_install_is_kept() {
    let root = tempfile::tempdir().unwrap();
    let pnpm_home = root.path().join("pnpm-home");
    fs::create_dir_all(&pnpm_home).unwrap();
    let current = pnpm_home.join("nodejs_current");
    std::os::unix::fs::symlink(pnpm_home.join("nodejs/18.12.1/bin/node"), &current).unwrap();
    let mut removed_names = HashSet::new();

    let removed = remove_legacy_node_installs(Some(&pnpm_home), &mut removed_names).unwrap();

    assert!(!removed);
    assert!(current.symlink_metadata().is_ok());
}

#[cfg(unix)]
#[test]
fn a_legacy_install_and_the_current_link_into_it_are_removed() {
    let root = tempfile::tempdir().unwrap();
    let pnpm_home = root.path().join("pnpm-home");
    let install = pnpm_home.join("nodejs/18.12.1");
    fs::create_dir_all(install.join("bin")).unwrap();
    let current = pnpm_home.join("nodejs_current");
    std::os::unix::fs::symlink(&install, &current).unwrap();
    let mut removed_names = HashSet::new();

    let removed = remove_legacy_node_installs(Some(&pnpm_home), &mut removed_names).unwrap();

    assert!(removed);
    assert!(!install.exists());
    assert!(current.symlink_metadata().is_err());
    assert_eq!(removed_names, HashSet::from(["18.12.1".to_string()]));
}

#[test]
fn without_a_pnpm_home_nothing_is_removed() {
    let mut removed_names = HashSet::new();

    assert!(!remove_legacy_node_installs(None, &mut removed_names).unwrap());
    assert!(removed_names.is_empty());
}
