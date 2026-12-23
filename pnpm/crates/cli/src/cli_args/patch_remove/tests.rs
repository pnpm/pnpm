use super::{
    DialoguerPatchRemovePrompt,
    PatchRemoveArgs,
    PatchRemoveError,
    PatchRemovePrompt,
    patches_from_selected_indices,
    patches_to_remove,
    select_patches_from_indices,
};
use crate::{
    cli_args::patch_state::StateFileError,
    state::State,
};
use indexmap::IndexMap;
use pnpm_patching::PatchFileRemovalError;
use std::{
    io::IsTerminal,
    path::Path,
};

#[test]
fn explicit_patch_args_skip_prompt() {
    let selected = patches_to_remove(
        vec!["pkg".to_string()],
        &IndexMap::new(),
        &FakePrompt { selected: vec![], called: std::cell::Cell::new(false) },
    )
    .expect("selected patches");

    assert_eq!(selected, vec!["pkg"]);
}

#[test]
fn empty_patch_args_prompt_for_available_patches() {
    let patched_dependencies =
        IndexMap::from([("pkg".to_string(), "patches/pkg.patch".to_string())]);
    let prompt =
        FakePrompt { selected: vec!["pkg".to_string()], called: std::cell::Cell::new(false) };

    let selected =
        patches_to_remove(Vec::new(), &patched_dependencies, &prompt).expect("selected patch");

    assert_eq!(selected, vec!["pkg"]);
    assert!(prompt.called.get());
}

#[test]
fn empty_patch_args_without_patches_errors() {
    let err = patches_to_remove(
        Vec::new(),
        &IndexMap::new(),
        &FakePrompt { selected: vec![], called: std::cell::Cell::new(false) },
    )
    .expect_err("no patches should error");

    assert!(matches!(err, PatchRemoveError::NoPatchesToRemove));
}

#[test]
fn empty_prompt_selection_is_treated_as_no_patches_to_remove() {
    let patched_dependencies =
        IndexMap::from([("pkg".to_string(), "patches/pkg.patch".to_string())]);

    let err = patches_to_remove(
        Vec::new(),
        &patched_dependencies,
        &FakePrompt { selected: vec![], called: std::cell::Cell::new(false) },
    )
    .expect_err("empty prompt selection should error");

    assert!(matches!(err, PatchRemoveError::NoPatchesToRemove));
}

#[test]
fn selected_prompt_indices_are_mapped_to_patch_names() {
    let patches = vec!["first".to_string(), "second".to_string(), "third".to_string()];

    assert_eq!(
        patches_from_selected_indices(&patches, vec![2, 0]),
        vec!["third".to_string(), "first".to_string()],
    );
}

#[test]
fn select_patches_from_indices_maps_selected_indices() {
    let patches = vec!["first".to_string(), "second".to_string(), "third".to_string()];

    let selected = select_patches_from_indices(&patches, |_| Ok(vec![1, 2]))
        .expect("selected patches from indices");

    assert_eq!(selected, vec!["second".to_string(), "third".to_string()]);
}

#[test]
fn dialoguer_prompt_reports_cancellation_when_stdin_is_not_interactive() {
    assert!(!std::io::stdin().is_terminal(), "test requires non-interactive stdin");

    let prompt = DialoguerPatchRemovePrompt;
    let err = prompt
        .select_patches(&["pkg".to_string()])
        .expect_err("prompt should cancel");

    assert!(matches!(err, PatchRemoveError::Canceled));
}

#[test]
fn run_rejects_configured_patches_dir_outside_project() {
    let tmp = tempfile::tempdir().expect("temp dir");
    std::fs::write(tmp.path().join("package.json"), "{}").expect("write package.json");

    let mut config = pnpm_config::Config::new();
    config.workspace_dir = Some(tmp.path().to_path_buf());
    config.patches_dir = Some("../patches".to_string());
    config.patched_dependencies =
        Some(IndexMap::from([("pkg@1.0.0".to_string(), "patches/pkg.patch".to_string())]));
    let config: &'static pnpm_config::Config = Box::leak(Box::new(config));
    let state = State {
        tarball_mem_cache: std::sync::Arc::new(pnpm_tarball::MemCache::default()),
        http_client: std::sync::Arc::new(pnpm_network::ThrottledClient::default()),
        config,
        manifest: pnpm_package_manifest::PackageManifest::from_path(
            tmp.path().join("package.json"),
        )
        .expect("package manifest"),
        lockfile: pnpm_lockfile::LazyLockfile::disabled(),
        resolved_packages: pnpm_package_manager::ResolvedPackages::new(),
        dedicated: None,
        discovered_workspace: None,
    };

    let err = PatchRemoveArgs { patches: vec!["pkg@1.0.0".to_string()] }
        .run(tmp.path(), &state)
        .expect_err("outside patches dir should error");

    assert!(matches!(
        err,
        PatchRemoveError::RemovePatchFiles(PatchFileRemovalError::PatchesDirOutsideProject { .. }),
    ));
}

#[test]
fn run_keeps_patch_file_still_used_by_remaining_entries() {
    let tmp = tempfile::tempdir().expect("temp dir");
    std::fs::write(tmp.path().join("package.json"), "{}").expect("write package.json");
    let patch_file = tmp.path().join("patches/shared.patch");
    std::fs::create_dir_all(patch_file.parent().expect("patch parent"))
        .expect("create patches dir");
    std::fs::write(&patch_file, "shared patch").expect("write shared patch");

    let mut config = pnpm_config::Config::new();
    config.workspace_dir = Some(tmp.path().to_path_buf());
    config.modules_dir = tmp.path().join("node_modules");
    config.patched_dependencies = Some(IndexMap::from([
        ("first@1.0.0".to_string(), "patches/shared.patch".to_string()),
        ("second@1.0.0".to_string(), "patches/shared.patch".to_string()),
    ]));
    let config: &'static pnpm_config::Config = Box::leak(Box::new(config));
    let state = State {
        tarball_mem_cache: std::sync::Arc::new(pnpm_tarball::MemCache::default()),
        http_client: std::sync::Arc::new(pnpm_network::ThrottledClient::default()),
        config,
        manifest: pnpm_package_manifest::PackageManifest::from_path(
            tmp.path().join("package.json"),
        )
        .expect("package manifest"),
        lockfile: pnpm_lockfile::LazyLockfile::disabled(),
        resolved_packages: pnpm_package_manager::ResolvedPackages::new(),
        dedicated: None,
        discovered_workspace: None,
    };

    PatchRemoveArgs { patches: vec!["first@1.0.0".to_string()] }
        .run(tmp.path(), &state)
        .expect("remove first patch entry");

    assert_eq!(std::fs::read_to_string(&patch_file).expect("shared patch file"), "shared patch");
}

#[test]
fn run_edits_only_the_declarations_and_keeps_the_files_they_still_name() {
    let tmp = tempfile::tempdir().expect("temp dir");
    std::fs::write(tmp.path().join("package.json"), "{}").expect("write package.json");
    let manifest = tmp.path().join("pnpm-workspace.yaml");
    std::fs::write(
        &manifest,
        concat!(
            "packages:\n",
            "  - .\n",
            "patchedDependencies:\n",
            "  local@1.0.0: patches/local.patch\n",
            "  sharing@1.0.0: patches/shared.patch\n",
            "  retargeted@1.0.0: patches/shared.patch\n",
        ),
    )
    .expect("write workspace manifest");
    std::fs::create_dir_all(tmp.path().join("patches")).expect("create patches dir");
    for patch_file in ["patches/local.patch", "patches/shared.patch", "patches/hook.patch"] {
        std::fs::write(tmp.path().join(patch_file), "patch").expect("write patch");
    }

    let mut config = pnpm_config::Config::new();
    config.workspace_dir = Some(tmp.path().to_path_buf());
    config.modules_dir = tmp.path().join("node_modules");
    config.patched_dependencies = Some(IndexMap::from([
        ("local@1.0.0".to_string(), "patches/local.patch".to_string()),
        ("sharing@1.0.0".to_string(), "patches/shared.patch".to_string()),
        ("retargeted@1.0.0".to_string(), "patches/hook.patch".to_string()),
        (
            "supplied@1.0.0".to_string(),
            "node_modules/.pnpm-config/policy/supplied.patch".to_string(),
        ),
    ]));
    let config: &'static pnpm_config::Config = Box::leak(Box::new(config));
    let state = State {
        tarball_mem_cache: std::sync::Arc::new(pnpm_tarball::MemCache::default()),
        http_client: std::sync::Arc::new(pnpm_network::ThrottledClient::default()),
        config,
        manifest: pnpm_package_manifest::PackageManifest::from_path(
            tmp.path().join("package.json"),
        )
        .expect("package manifest"),
        lockfile: pnpm_lockfile::LazyLockfile::disabled(),
        resolved_packages: pnpm_package_manager::ResolvedPackages::new(),
        dedicated: None,
        discovered_workspace: None,
    };

    PatchRemoveArgs { patches: vec!["local@1.0.0".to_string(), "sharing@1.0.0".to_string()] }
        .run(tmp.path(), &state)
        .expect("remove the patch entries");

    assert_eq!(
        std::fs::read_to_string(&manifest).expect("workspace manifest"),
        "packages:\n  - .\npatchedDependencies:\n  retargeted@1.0.0: patches/shared.patch\n",
    );
    let exists = |patch_file: &str| tmp.path().join(patch_file).exists();
    assert!(!exists("patches/local.patch"));
    assert!(exists("patches/shared.patch"), "the retained declaration still names it");
}

struct FakePrompt {
    selected: Vec<String>,
    called: std::cell::Cell<bool>,
}

impl PatchRemovePrompt for FakePrompt {
    fn select_patches(&self, _patches: &[String]) -> Result<Vec<String>, PatchRemoveError> {
        self.called.set(true);
        Ok(self.selected.clone())
    }
}

/// A project with one patch, `pkg@1.0.0`, whose `state.json` the caller
/// writes through `write_state`.
fn run_patch_remove_with_state(
    write_state: impl FnOnce(&Path),
) -> (tempfile::TempDir, std::path::PathBuf, PatchRemoveError) {
    let tmp = tempfile::tempdir().expect("temp dir");
    std::fs::write(tmp.path().join("package.json"), "{}").expect("write package.json");
    let patch_file = tmp.path().join("patches/pkg.patch");
    std::fs::create_dir_all(patch_file.parent().expect("patch parent"))
        .expect("create patches dir");
    std::fs::write(&patch_file, "patch").expect("write patch");
    let modules_dir = tmp.path().join("node_modules");
    std::fs::create_dir_all(modules_dir.join(".pnpm_patches")).expect("create state dir");
    write_state(&modules_dir.join(".pnpm_patches/state.json"));

    let mut config = pnpm_config::Config::new();
    config.workspace_dir = Some(tmp.path().to_path_buf());
    config.modules_dir = modules_dir;
    config.patched_dependencies =
        Some(IndexMap::from([("pkg@1.0.0".to_string(), "patches/pkg.patch".to_string())]));
    let config: &'static pnpm_config::Config = Box::leak(Box::new(config));
    let state = State {
        tarball_mem_cache: std::sync::Arc::new(pnpm_tarball::MemCache::default()),
        http_client: std::sync::Arc::new(pnpm_network::ThrottledClient::default()),
        config,
        manifest: pnpm_package_manifest::PackageManifest::from_path(
            tmp.path().join("package.json"),
        )
        .expect("package manifest"),
        lockfile: pnpm_lockfile::LazyLockfile::disabled(),
        resolved_packages: pnpm_package_manager::ResolvedPackages::new(),
        dedicated: None,
        discovered_workspace: None,
    };

    let err = PatchRemoveArgs { patches: vec!["pkg@1.0.0".to_string()] }
        .run(tmp.path(), &state)
        .expect_err("unsafe patch state should error");
    (tmp, patch_file, err)
}

#[test]
fn run_rejects_malformed_patch_state_before_removing_patches() {
    let (_tmp, patch_file, err) = run_patch_remove_with_state(|state_file| {
        std::fs::write(state_file, "{").expect("write state");
    });

    assert!(matches!(err, PatchRemoveError::StateFile(StateFileError::Parse { .. })), "{err:?}");
    assert!(patch_file.exists());
}

#[cfg(unix)]
#[test]
fn run_rejects_symlinked_patch_state_file_before_removing_patches() {
    let outside = tempfile::tempdir().expect("outside dir");
    let outside_state = outside.path().join("state.json");
    std::fs::write(&outside_state, "{}").expect("write outside state");
    let (_tmp, patch_file, err) = run_patch_remove_with_state(|state_file| {
        std::os::unix::fs::symlink(&outside_state, state_file).expect("symlink state");
    });

    assert!(
        matches!(err, PatchRemoveError::StateFile(StateFileError::UnsafePath { .. })),
        "{err:?}",
    );
    assert!(patch_file.exists());
    assert_eq!(std::fs::read_to_string(&outside_state).expect("outside state"), "{}");
}
