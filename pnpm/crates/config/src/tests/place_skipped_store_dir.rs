use super::super::{
    Config,
    GetHomeDir,
    LinkProbe,
};
use pnpm_store_dir::StoreDir;
use pretty_assertions::assert_eq;
use std::{
    fs,
    path::{
        Path,
        PathBuf,
    },
};
use tempfile::tempdir;

/// A home store on another volume: only a directory named `mount` accepts
/// a hard link from the project.
struct MountVolume;
impl GetHomeDir for MountVolume {
    fn home_dir() -> Option<PathBuf> {
        Some(PathBuf::from("/home-volume"))
    }
}
impl LinkProbe for MountVolume {
    fn can_link_between_dirs(_: &Path, to_dir: &Path) -> bool {
        to_dir.ends_with("mount")
    }
}

fn unplaced_config() -> Config {
    let mut config = Config::new();
    config.store_dir = StoreDir::new("/home-volume/pnpm/store");
    config.skip_store_dir_resolution = true;
    config.store_dir_placement_skipped = true;
    config
}

#[test]
fn an_unplaced_store_moves_to_the_project_volume() {
    let tmp = tempdir().expect("create tempdir");
    let mount = dunce::canonicalize(tmp.path()).expect("canonicalize tempdir").join("mount");
    let project = mount.join("project");
    fs::create_dir_all(&project).expect("create project dir");

    let mut config = unplaced_config();
    config.place_skipped_store_dir::<MountVolume>(&project);

    assert_eq!(config.store_dir, StoreDir::new(mount.join(".pnpm-store")));
    assert_eq!(config.global_virtual_store_dir, config.store_dir.links());
    assert!(!config.skip_store_dir_resolution);
    assert!(!config.store_dir_placement_skipped);
}

#[test]
fn a_store_the_load_placed_stays() {
    let tmp = tempdir().expect("create tempdir");
    let project = tmp.path().join("mount/project");
    fs::create_dir_all(&project).expect("create project dir");

    let mut config = unplaced_config();
    config.store_dir_placement_skipped = false;
    config.place_skipped_store_dir::<MountVolume>(&project);

    assert_eq!(config.store_dir, StoreDir::new("/home-volume/pnpm/store"));
}

#[test]
fn workspace_members_use_the_workspace_store() {
    let tmp = tempdir().expect("create tempdir");
    let workspace = dunce::canonicalize(tmp.path()).expect("canonicalize tempdir").join("mount");
    let member = workspace.join("packages/app");
    fs::create_dir_all(&member).expect("create workspace member");
    let expected = StoreDir::new(workspace.join("node_modules/.pnpm-store"));

    for shared_workspace_lockfile in [true, false] {
        for dir in [&workspace, &member] {
            let mut config = unplaced_config();
            config.workspace_dir = Some(workspace.clone());
            config.shared_workspace_lockfile = shared_workspace_lockfile;
            config.place_skipped_store_dir::<MountVolume>(dir);

            assert_eq!(config.store_dir, expected);
        }
    }
}
