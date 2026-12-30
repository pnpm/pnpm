use super::installed_link_target;
use pnpm_fs::symlink_dir_with_contents;
use std::fs;
use tempfile::tempdir;

/// The link names the virtual store through `alias`, another path of the
/// project, as a link written under a Windows short name does.
#[test]
fn recognizes_a_dangling_link_that_spells_the_virtual_store_differently() {
    let dir = tempdir().expect("create a temporary directory");
    let project = dir.path().join("project");
    let modules_dir = project.join("node_modules");
    let slot_dir = modules_dir.join(".pnpm");
    fs::create_dir_all(&slot_dir).expect("create the virtual store");
    fs::create_dir_all(project.join("src")).expect("create a user directory");
    let alias = dir.path().join("alias");
    pnpm_fs::symlink_dir(&project, &alias).expect("create the alias");
    let link = |name: &str, target: &str| {
        let target = alias.join(target);
        symlink_dir_with_contents(&target, &target, &modules_dir.join(name))
            .expect("create the link");
    };
    link("installed", "node_modules/.pnpm/foo@1.0.0/node_modules/foo");
    link("users-own", "src/gone");

    let is_installed =
        |name: &str| installed_link_target(&modules_dir, name, &[&slot_dir]).is_some();
    assert!(is_installed("installed"));
    assert!(!is_installed("users-own"));
}
