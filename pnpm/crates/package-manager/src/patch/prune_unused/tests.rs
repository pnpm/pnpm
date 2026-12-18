use super::UnusedPatchPrune;
use indexmap::IndexMap;
use pnpm_config::Config;
use pnpm_reporter::SilentReporter;
use pretty_assertions::assert_eq;
use std::fs;

fn workspace(manifest: &str, patch_files: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(dir.path().join("pnpm-workspace.yaml"), manifest).expect("write manifest");
    fs::create_dir(dir.path().join("patches")).expect("create patches dir");
    for patch_file in patch_files {
        fs::write(dir.path().join(patch_file), "patch").expect("write patch file");
    }
    dir
}

fn config(dir: &tempfile::TempDir, patched_dependencies: &[(&str, &str)]) -> Config {
    Config {
        workspace_dir: Some(dir.path().to_path_buf()),
        patched_dependencies: Some(
            patched_dependencies
                .iter()
                .map(|(key, patch_file)| (key.to_string(), patch_file.to_string()))
                .collect::<IndexMap<_, _>>(),
        ),
        ..Config::default()
    }
}

#[test]
fn only_entries_the_manifest_declares_are_pruned() {
    let dir = workspace(
        "patchedDependencies:\n  declared@1.0.0: patches/declared.patch\n  kept@1.0.0: patches/kept.patch\n",
        &["patches/declared.patch", "patches/kept.patch", "patches/hooked.patch"],
    );
    let config = config(
        &dir,
        &[
            ("declared@1.0.0", "patches/declared.patch"),
            ("kept@1.0.0", "patches/kept.patch"),
            ("hooked@1.0.0", "patches/hooked.patch"),
        ],
    );

    let prune = UnusedPatchPrune::plan(
        &config,
        vec!["declared@1.0.0".to_string(), "hooked@1.0.0".to_string()],
    )
    .expect("plan")
    .expect("a patch to prune");
    assert_eq!(prune.patches(), ["declared@1.0.0"]);
    prune.run::<SilentReporter>().expect("prune");

    assert_eq!(
        fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).expect("read manifest"),
        "patchedDependencies:\n  kept@1.0.0: patches/kept.patch\n",
    );
    assert!(
        !dir.path()
            .join("patches/declared.patch")
            .exists(),
    );
    assert!(
        dir.path()
            .join("patches/kept.patch")
            .exists(),
    );
    assert!(
        dir.path()
            .join("patches/hooked.patch")
            .exists(),
    );
}

#[test]
fn a_patch_file_outside_patches_dir_fails_the_plan_before_anything_is_removed() {
    let manifest = "patchedDependencies:\n  stray@1.0.0: stray.patch\n";
    let dir = workspace(manifest, &["stray.patch"]);
    let config = config(&dir, &[("stray@1.0.0", "stray.patch")]);

    let error = UnusedPatchPrune::plan(&config, vec!["stray@1.0.0".to_string()])
        .expect_err("a patch file outside patchesDir");

    dbg!(&error);
    assert!(matches!(
        error,
        super::PruneUnusedPatchesError::RemovePatchFiles(
            pnpm_patching::PatchFileRemovalError::PatchFileOutsidePatchesDir { .. },
        ),
    ));
    assert_eq!(
        fs::read_to_string(dir.path().join("pnpm-workspace.yaml")).expect("read manifest"),
        manifest,
    );
    assert!(dir.path().join("stray.patch").exists());
}
