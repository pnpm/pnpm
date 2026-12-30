use super::lock_workspace_manifest;
use crate::{
    UpdateWorkspaceManifestOptions,
    WORKSPACE_MANIFEST_FILENAME,
    scaffold_allow_builds,
    set_overrides,
    update_workspace_manifest,
    update_workspace_setting,
};
use std::{
    fs::{
        self,
        File,
    },
    path::Path,
    sync::{
        Barrier,
        mpsc,
    },
    time::Duration,
};
use tempfile::TempDir;

const ROUNDS: usize = 8;

type Writer = fn(&Path, usize);

/// Start together with the other writers of `barrier`. The rounds do not wait
/// for each other: a writer that panics would leave the rest waiting forever.
fn write_rounds(write: Writer, dir: &Path, barrier: &Barrier) {
    barrier.wait();
    for round in 0..ROUNDS {
        write(dir, round);
    }
}

fn add_age_exclude(dir: &Path, exclude: String) {
    update_workspace_manifest(
        dir,
        &UpdateWorkspaceManifestOptions {
            added_minimum_release_age_excludes: &[exclude],
            ..Default::default()
        },
    )
    .expect("add a release age exclusion");
}

/// Check that a writer of `dir` gets the lock only once `held` is released.
fn assert_waits_for(held: File, dir: &Path) {
    let (sender, receiver) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let _lock = lock_workspace_manifest(dir).expect("lock the manifest again");
            sender
                .send(())
                .expect("report the lock");
        });
        receiver
            .recv_timeout(Duration::from_millis(200))
            .expect_err("the second writer waits for the first");
        drop(held);
        receiver.recv().expect("the second writer gets the lock");
    });
}

#[test]
fn concurrent_writers_keep_the_entries_of_each_other() {
    let dir = TempDir::new().expect("temp dir");
    let dir = dir.path();
    let manifest_path = dir.join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(&manifest_path, "packages:\n  - 'packages/*'\n").expect("seed manifest");

    let writers: [Writer; 4] = [
        |dir, round| add_age_exclude(dir, format!("aged{round}@1.0.0")),
        |dir, round| {
            scaffold_allow_builds(dir, [format!("built{round}").as_str()])
                .expect("scaffold a build decision");
        },
        |dir, round| {
            set_overrides(dir, [(format!("overridden{round}").as_str(), "1.0.0")])
                .expect("set an override");
        },
        |dir, round| {
            update_workspace_setting(dir, &format!("setting{round}"), &true.into())
                .expect("set a setting");
        },
    ];
    let barrier = Barrier::new(writers.len());
    std::thread::scope(|scope| {
        for write in writers {
            let barrier = &barrier;
            scope.spawn(move || write_rounds(write, dir, barrier));
        }
    });

    let manifest = fs::read_to_string(&manifest_path).expect("read workspace manifest");
    for round in 0..ROUNDS {
        for entry in ["aged", "built", "overridden", "setting"] {
            let entry = format!("{entry}{round}");
            assert!(manifest.contains(&entry), "missing {entry} in:\n{manifest}");
        }
    }
}

#[cfg(unix)]
#[test]
fn replacing_a_symlinked_manifest_keeps_the_lock() {
    let dir = TempDir::new().expect("temp dir");
    let manifest_path = dir.path().join(WORKSPACE_MANIFEST_FILENAME);
    fs::write(dir.path().join("target.yaml"), "packages: []\n").expect("write link target");
    std::os::unix::fs::symlink("target.yaml", &manifest_path).expect("symlink the manifest");

    let held = lock_workspace_manifest(dir.path()).expect("lock the symlinked manifest");
    fs::remove_file(&manifest_path).expect("remove the link");
    fs::write(&manifest_path, "packages: []\n").expect("write a regular manifest");

    assert_waits_for(held, dir.path());
}

#[test]
fn a_relative_dir_without_a_manifest_is_written() {
    let dir = tempfile::tempdir_in(".").expect("temp dir in the working directory");
    let relative = Path::new(".")
        .join(
            dir.path()
                .file_name()
                .expect("temp dir name"),
        );

    add_age_exclude(&relative, "member@1.0.0".to_string());

    let manifest = fs::read_to_string(dir.path().join(WORKSPACE_MANIFEST_FILENAME))
        .expect("read workspace manifest");
    assert!(manifest.contains("member@1.0.0"), "{manifest}");
}

#[test]
fn a_relative_and_an_absolute_dir_share_the_lock() {
    let dir = tempfile::tempdir_in(".").expect("temp dir in the working directory");
    let relative = Path::new(".")
        .join(
            dir.path()
                .file_name()
                .expect("temp dir name"),
        );
    let absolute = fs::canonicalize(dir.path()).expect("resolve the temp dir");

    let held = lock_workspace_manifest(&absolute).expect("lock the absolute dir");
    assert_waits_for(held, &relative);
}
