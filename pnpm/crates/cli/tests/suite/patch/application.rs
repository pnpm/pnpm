use super::{
    BINDING_GYP_DELETION_HUNK,
    GYPFILE_FALSE_REMOVAL_PATCH,
    IS_POSITIVE_BINDING_GYP_PATCH,
    IS_POSITIVE_HOOKS_FILE_PATCH,
    IS_POSITIVE_POSTINSTALL_PATCH,
    MANIFEST_DELETION_PATCH,
    MARKER_PATCH,
    assert_patch_apply_failure,
    assert_patch_install_scenario,
    is_positive_store_row,
    pacquet,
    patch_file_hash,
    read_installed_index,
    read_wanted_lockfile,
    remove_dir_if_exists,
    setup_configured_patch,
    setup_configured_patch_with_yaml,
    snapshot_keys,
};
use crate::_utils::{
    append_workspace_yaml_key,
    enable_gvs_in_workspace_yaml,
};
use assert_cmd::assert::OutputAssertExt;
use pnpm_testing_utils_registry::{
    bin::{
        AddMockedRegistry,
        CommandTempCwd,
    },
    fs::bump_mtime,
    git_repo::GitRepoFixture,
};
use serde_json::Value;
use std::{
    fs,
    path::Path,
};

/// The map records the hash bare, so replacing the parenthesized form reaches
/// only the segments and leaves `patchedDependencies` alone.
fn rewrite_patch_hash_segments(workspace: &Path, patch_hash: &str, replacement: &str) {
    rewrite_lockfile_patch_hash_segments(
        &workspace.join("pnpm-lock.yaml"),
        patch_hash,
        replacement,
    );
}

fn save_wanted_lockfile_as_v9(workspace: &Path) {
    read_wanted_lockfile(workspace)
        .save_to_path_as(
            pnpm_lockfile::LockfileFormat::V9,
            &workspace.join("pnpm-lock.yaml"),
            pnpm_lockfile::SymlinkedLockfile::Refuse,
        )
        .expect("save v9 lockfile");
}

fn rewrite_lockfile_patch_hash_segments(lockfile_path: &Path, patch_hash: &str, replacement: &str) {
    let text = fs::read_to_string(lockfile_path).expect("read the lockfile");
    let rewritten = text.replace(&format!("(patch_hash={patch_hash})"), replacement);
    assert_ne!(rewritten, text, "the lockfile must carry a patch hash to rewrite");
    fs::write(lockfile_path, rewritten).expect("write the lockfile");
    bump_mtime(lockfile_path);
}

const STALE_PATCH_HASH_SEGMENT: &str =
    "(patch_hash=0000000000000000000000000000000000000000000000000000000000000000)";

#[test]
fn install_level_exact_version_patch_applies_with_frozen_reinstall() {
    assert_patch_install_scenario("is-positive@1.0.0", "is-positive@1.0.0.patch", "");
}

#[test]
fn install_level_range_patch_applies_with_frozen_reinstall() {
    assert_patch_install_scenario("is-positive@1", "is-positive@1.patch", "");
}

#[test]
fn install_level_patch_applies_when_scripts_are_ignored() {
    assert_patch_install_scenario(
        "is-positive@1.0.0",
        "is-positive@1.0.0.patch",
        "ignoreScripts: true\n",
    );
}

/// An empty `allowBuilds` forbids every build, but a
/// patch is not a build; it still applies.
#[test]
fn install_level_patch_applies_when_the_package_is_not_in_allow_builds() {
    assert_patch_install_scenario(
        "is-positive@1.0.0",
        "is-positive@1.0.0.patch",
        "allowBuilds: {}\n",
    );
}

/// Regression test for <https://github.com/pnpm/pnpm/issues/14648>.
#[test]
fn install_level_patch_that_adds_install_scripts_asks_for_approval() {
    let (root, workspace, npmrc_info) =
        setup_configured_patch("is-positive@1.0.0", "is-positive@1.0.0.patch");
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("patches").join("is-positive@1.0.0.patch"),
        IS_POSITIVE_POSTINSTALL_PATCH,
    )
    .expect("write the postinstall patch");
    let marker = workspace.join("node_modules/is-positive/postinstall-ran.txt");

    let output = pacquet(&workspace, ["install"]).output().expect("run install");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    eprintln!("unapproved install:\n{combined}");
    assert!(!output.status.success(), "an unapproved build must fail under strictDepBuilds");
    // The package name is not matched here: the diagnostic wraps it
    // across lines.
    assert!(
        combined.contains("ERR_PNPM_IGNORED_BUILDS") && combined.contains("Ignored build scripts"),
        "expected the patched package to be reported as an ignored build; got:\n{combined}",
    );
    assert!(!marker.exists(), "the postinstall must not run before it is approved");

    // Approving the build is what `pnpm approve-builds` writes.
    append_workspace_yaml_key(
        &workspace,
        "allowBuilds",
        serde_json::json!({ "is-positive": true }),
    );
    remove_dir_if_exists(&workspace.join("node_modules"));
    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    assert!(marker.exists(), "the approved postinstall must run");

    drop((root, mock_instance));
}

/// A patched package with no build to run caches its overlay under a
/// dep-graph-free key, which `--ignore-scripts` is the cheapest way to
/// produce. Deciding `requiresBuild` any later than that key is composed
/// reads the key back and skips the build the approval just allowed.
#[test]
fn install_level_patch_that_adds_install_scripts_outlives_a_pre_fix_cache_entry() {
    let (root, workspace, npmrc_info) = setup_configured_patch_with_yaml(
        "is-positive@1.0.0",
        "is-positive@1.0.0.patch",
        "allowBuilds:\n  is-positive: true\n",
    );
    let AddMockedRegistry { mock_instance, store_dir, .. } = npmrc_info;
    fs::write(
        workspace.join("patches").join("is-positive@1.0.0.patch"),
        IS_POSITIVE_POSTINSTALL_PATCH,
    )
    .expect("write the postinstall patch");
    let marker = workspace.join("node_modules/is-positive/postinstall-ran.txt");

    pacquet(&workspace, ["install", "--ignore-scripts", "--reporter=silent"]).assert().success();
    assert!(!marker.exists(), "--ignore-scripts must not run the postinstall");
    let cache_keys: Vec<String> = is_positive_store_row(&store_dir).side_effects
        .expect("a patched package populates `sideEffects`")
        .into_keys()
        .collect();
    assert!(
        cache_keys
            .iter()
            .any(|key| !key.contains(";deps=")),
        "the store must hold the dep-graph-free key a pre-fix pnpm 12 wrote; got {cache_keys:?}",
    );

    remove_dir_if_exists(&workspace.join("node_modules"));
    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    assert!(marker.exists(), "the pre-fix cache entry must not suppress the build");

    drop((root, mock_instance));
}

/// A patch can introduce build work without touching `scripts`: the
/// lifecycle runner reads a `binding.gyp` as `node-gyp rebuild`.
#[test]
fn install_level_patch_that_adds_a_binding_gyp_asks_for_approval() {
    let (root, workspace, npmrc_info) =
        setup_configured_patch("is-positive@1.0.0", "is-positive@1.0.0.patch");
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("patches").join("is-positive@1.0.0.patch"),
        IS_POSITIVE_BINDING_GYP_PATCH,
    )
    .expect("write the binding.gyp patch");

    let output = pacquet(&workspace, ["install"]).output().expect("run install");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    eprintln!("unapproved install:\n{combined}");
    assert!(!output.status.success(), "an unapproved native build must fail the install");
    assert!(
        combined.contains("ERR_PNPM_IGNORED_BUILDS"),
        "expected the patched package to be reported as an ignored build; got:\n{combined}",
    );

    drop((root, mock_instance));
}

/// Only entries below a `.hooks` directory are hooks, so a plain file by
/// that name must not hold the install for an approval it does not need.
#[test]
fn install_level_patch_that_adds_a_hooks_file_does_not_ask_for_approval() {
    let (root, workspace, npmrc_info) =
        setup_configured_patch("is-positive@1.0.0", "is-positive@1.0.0.patch");
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("patches").join("is-positive@1.0.0.patch"),
        IS_POSITIVE_HOOKS_FILE_PATCH,
    )
    .expect("write the .hooks file patch");

    let output = pacquet(&workspace, ["install"]).output().expect("run install");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    eprintln!("install:\n{combined}");
    assert!(output.status.success(), "a plain `.hooks` file must not fail the install");
    assert!(
        !combined.contains("ERR_PNPM_IGNORED_BUILDS"),
        "the package must not be reported as an ignored build; got:\n{combined}",
    );
    let hooks = workspace.join("node_modules/is-positive/.hooks");
    assert!(hooks.is_file(), "the patch writes a plain file");

    drop((root, mock_instance));
}

/// Regression test for <https://github.com/pnpm/pnpm/issues/14273>.
#[test]
fn git_dependency_patch_applies_on_fresh_and_frozen_install() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry {
        mock_instance, store_dir, cache_dir, ..
    } = npmrc_info;
    let repo = GitRepoFixture::init(root.path(), "patched-git-dependency");
    repo.write_file(
        "package.json",
        &serde_json::json!({
            "name": "is-positive",
            "version": "3.1.0",
            "main": "index.js",
        })
        .to_string(),
    );
    repo.write_file("index.js", "module.exports = true\n");
    let commit = repo.commit("initial package");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "is-positive": repo.git_url_at(&commit),
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::create_dir_all(workspace.join("patches")).expect("create patches dir");
    fs::write(workspace.join("patches/is-positive@3.1.0.patch"), MARKER_PATCH)
        .expect("write patch file");
    append_workspace_yaml_key(
        &workspace,
        "patchedDependencies",
        "\n  is-positive@3.1.0: patches/is-positive@3.1.0.patch",
    );

    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    let marker = workspace.join("node_modules/is-positive/patched-marker.txt");
    assert_eq!(fs::read_to_string(&marker).expect("read fresh marker"), "patched\n");
    let patch_hash = patch_file_hash(&workspace, "is-positive@3.1.0.patch");
    let snapshots = snapshot_keys(&read_wanted_lockfile(&workspace));
    assert!(
        snapshots
            .iter()
            .any(|key| key.contains(&format!("(patch_hash={patch_hash})"))),
        "snapshots: {snapshots:?}",
    );

    remove_dir_if_exists(&workspace.join("node_modules"));
    remove_dir_if_exists(&store_dir);
    remove_dir_if_exists(&cache_dir);
    pacquet(&workspace, ["install", "--frozen-lockfile", "--reporter=silent"]).assert().success();
    assert_eq!(fs::read_to_string(&marker).expect("read frozen marker"), "patched\n");

    drop((root, mock_instance));
}

#[test]
fn wildcard_patch_applies_to_a_local_directory_on_fresh_and_frozen_install() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let local_dir = workspace.join("local-pkg");
    fs::create_dir_all(&local_dir).expect("create local package");
    fs::write(
        local_dir.join("package.json"),
        serde_json::json!({ "name": "is-positive", "version": "3.1.0" }).to_string(),
    )
    .expect("write local package.json");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "is-positive": "file:./local-pkg" } }).to_string(),
    )
    .expect("write package.json");
    fs::create_dir_all(workspace.join("patches")).expect("create patches dir");
    fs::write(workspace.join("patches/is-positive.patch"), MARKER_PATCH).expect("write patch file");
    append_workspace_yaml_key(
        &workspace,
        "patchedDependencies",
        "\n  is-positive: patches/is-positive.patch",
    );

    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    let marker = workspace.join("node_modules/is-positive/patched-marker.txt");
    assert_eq!(fs::read_to_string(&marker).expect("read fresh marker"), "patched\n");
    let patch_hash = patch_file_hash(&workspace, "is-positive.patch");
    let snapshots = snapshot_keys(&read_wanted_lockfile(&workspace));
    assert!(
        snapshots.contains(&format!("is-positive@file:local-pkg(patch_hash={patch_hash})")),
        "snapshots: {snapshots:?}",
    );

    remove_dir_if_exists(&workspace.join("node_modules"));
    pacquet(&workspace, ["install", "--frozen-lockfile", "--reporter=silent"]).assert().success();
    assert_eq!(fs::read_to_string(&marker).expect("read frozen marker"), "patched\n");

    drop((root, mock_instance));
}

#[test]
fn install_level_modified_patch_is_reapplied() {
    assert_modified_patch_is_reapplied("");
}

/// The hoisted linker leaves a package already in place alone, a patched
/// one included. The edited patch changes the `patch_hash` in its dep
/// path, which is what sends it to the linker again.
#[test]
fn install_level_modified_patch_is_reapplied_with_hoisted_linker() {
    assert_modified_patch_is_reapplied("nodeLinker: hoisted\n");
}

fn assert_modified_patch_is_reapplied(extra_yaml: &str) {
    let (root, workspace, npmrc_info) = setup_configured_patch_with_yaml(
        "is-positive@1.0.0",
        "is-positive@1.0.0.patch",
        extra_yaml,
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    let installed = read_installed_index(&workspace);
    assert!(installed.contains("// patched"), "installed: {installed}");

    let patch_path = workspace.join("patches/is-positive@1.0.0.patch");
    let patch = fs::read_to_string(&patch_path).expect("read the patch file");
    fs::write(&patch_path, patch.replace("// patched", "// edited patch"))
        .expect("rewrite the patch file");

    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    let updated = read_installed_index(&workspace);
    assert!(updated.contains("// edited patch"), "updated: {updated}");

    drop((root, mock_instance));
}

/// Regression test for <https://github.com/pnpm/pnpm/issues/13307>.
#[test]
fn install_reads_patched_dependencies_written_by_pnpm_10() {
    let (root, workspace, npmrc_info) =
        setup_configured_patch("is-positive@1.0.0", "is-positive@1.0.0.patch");
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();

    let patch_hash = patch_file_hash(&workspace, "is-positive@1.0.0.patch");
    let lockfile_path = workspace.join("pnpm-lock.yaml");
    let v13_lockfile_text = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    save_wanted_lockfile_as_v9(&workspace);
    let v9_lockfile_text = fs::read_to_string(&lockfile_path).expect("read v9 pnpm-lock.yaml");
    let mut document: serde_json::Value = serde_json::from_str(&v9_lockfile_text).unwrap();
    let patch = &mut document["patchedDependencies"]["is-positive@1.0.0"];
    assert_eq!(patch, &patch_hash);
    *patch = serde_json::json!({"hash": patch_hash, "path": "patches/is-positive@1.0.0.patch"});
    let pnpm_10_text = document.to_string();
    fs::write(&lockfile_path, &pnpm_10_text).expect("write the pnpm 10 lockfile");

    remove_dir_if_exists(&workspace.join("node_modules"));
    pacquet(&workspace, ["install", "--frozen-lockfile", "--reporter=silent"]).assert().success();
    let frozen = read_installed_index(&workspace);
    assert!(frozen.contains("// patched"), "frozen: {frozen}");
    assert_eq!(
        fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml"),
        pnpm_10_text,
        "a frozen install must leave the lockfile alone",
    );

    remove_dir_if_exists(&workspace.join("node_modules"));
    let patch_path = workspace.join("patches/is-positive@1.0.0.patch");
    let patch = fs::read_to_string(&patch_path).expect("read the patch file");
    fs::write(&patch_path, patch.replace("// patched", "// edited patch"))
        .expect("rewrite the patch file");
    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    let installed = read_installed_index(&workspace);
    assert!(installed.contains("// edited patch"), "installed: {installed}");

    let edited_hash = patch_file_hash(&workspace, "is-positive@1.0.0.patch");
    let rewritten = fs::read_to_string(&lockfile_path).expect("read pnpm-lock.yaml");
    assert_eq!(
        rewritten,
        v13_lockfile_text.replace(&patch_hash, &edited_hash),
        "an install that rewrites the lockfile normalizes the entry to the bare hash",
    );

    drop((root, mock_instance));
}

/// `is-not-positive` depends on
/// `is-positive@^3.1.0`, which the override pins back onto the patched
/// `1.0.0`, so the patched package is reached twice yet resolves to a
/// single snapshot.
#[test]
fn install_level_patch_applies_to_a_package_reached_multiple_times() {
    let (root, workspace, npmrc_info) = setup_configured_patch_with_yaml(
        "is-positive@1.0.0",
        "is-positive@1.0.0.patch",
        "overrides:\n  is-positive: 1.0.0\n",
    );
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "is-positive": "1.0.0",
                "is-not-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("rewrite package.json");

    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();

    let installed = read_installed_index(&workspace);
    assert!(installed.contains("// patched"), "installed: {installed}");
    let patch_hash = patch_file_hash(&workspace, "is-positive@1.0.0.patch");
    assert_eq!(
        snapshot_keys(&read_wanted_lockfile(&workspace)),
        vec![
            "is-not-positive@1.0.0".to_string(),
            format!("is-positive@1.0.0(patch_hash={patch_hash})"),
        ],
    );

    drop((root, mock_instance));
}

/// The hoisted linker nests a second copy of a package under each
/// consumer when a version conflict keeps it out of the root, and every
/// copy has to carry the patch, the TypeScript CLI patches all of them.
/// `send` and `finalhandler` both need `debug@2.6.9` while the root pins
/// `debug@4.3.4`, so `2.6.9` nests twice.
///
/// The frozen replay covers the other half: it restores the package from
/// the side-effects cache instead of re-running the patch, so the cached
/// overlay has to reach every copy too.
#[test]
fn hoisted_patch_reaches_every_nested_copy_of_a_package() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "send": "0.17.1",
                "finalhandler": "1.1.2",
                "debug": "4.3.4",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    fs::create_dir_all(workspace.join("patches")).expect("create patches dir");
    fs::write(workspace.join("patches/debug.patch"), MARKER_PATCH).expect("write patch file");
    append_workspace_yaml_key(&workspace, "nodeLinker", "hoisted");
    append_workspace_yaml_key(
        &workspace,
        "patchedDependencies",
        "\n  debug@2.6.9: patches/debug.patch",
    );

    let nested_copies =
        [workspace.join("node_modules/send"), workspace.join("node_modules/finalhandler")];

    for frozen in [false, true] {
        remove_dir_if_exists(&workspace.join("node_modules"));
        let mut args = vec!["install", "--reporter=silent"];
        if frozen {
            args.push("--frozen-lockfile");
        }
        pacquet(&workspace, args).assert().success();

        for consumer in &nested_copies {
            let nested = consumer.join("node_modules/debug");
            assert_eq!(
                fs::read_to_string(nested.join("package.json"))
                    .ok()
                    .and_then(|manifest| serde_json::from_str::<Value>(&manifest).ok())
                    .and_then(|manifest| manifest["version"].as_str().map(ToOwned::to_owned)),
                Some("2.6.9".to_string()),
                "expected the conflicting debug@2.6.9 to nest under {}",
                consumer.display(),
            );
            assert!(
                nested.join("patched-marker.txt").is_file(),
                "unpatched nested copy at {} (frozen: {frozen})",
                nested.display(),
            );
        }
    }

    drop((root, mock_instance));
}

/// Prepends a line to `index.js`. The hunk's context still matches, at an
/// offset, on a copy that already carries the patch, so a second
/// application duplicates the line instead of being rejected.
const IS_POSITIVE_PREPEND_PATCH: &str = concat!(
    "diff --git a/index.js b/index.js\n",
    "--- a/index.js\n",
    "+++ b/index.js\n",
    "@@ -1,3 +1,4 @@\n",
    "+// patched\n",
    " 'use strict';\n",
    " \n",
    " module.exports = function (n) {\n",
);

/// Installs `is-positive@1.0.0` under [`IS_POSITIVE_PREPEND_PATCH`], whose hunk
/// also matches the file it was already applied to.
struct PrependPatchProject {
    _root: tempfile::TempDir,
    _npmrc_info: AddMockedRegistry,
    workspace: std::path::PathBuf,
}

impl PrependPatchProject {
    fn new(extra_yaml: &str) -> Self {
        let (root, workspace, npmrc_info) = setup_configured_patch_with_yaml(
            "is-positive@1.0.0",
            "is-positive@1.0.0.patch",
            extra_yaml,
        );
        fs::write(workspace.join("patches/is-positive@1.0.0.patch"), IS_POSITIVE_PREPEND_PATCH)
            .expect("write patch file");
        Self { _root: root, _npmrc_info: npmrc_info, workspace }
    }

    fn run_and_assert_patched_once(&self, args: &[&str]) {
        pacquet(&self.workspace, args.iter().copied()).assert().success();
        let index_js = read_installed_index(&self.workspace);
        assert_eq!(
            index_js.matches("// patched").count(),
            1,
            "after {args:?} is-positive/index.js is: {index_js}",
        );
    }

    fn assert_rebuild_keeps_the_patch_applied_once(&self) {
        self.run_and_assert_patched_once(&["install"]);
        self.run_and_assert_patched_once(&["rebuild"]);
        self.run_and_assert_patched_once(&["rebuild"]);

        // The store must not have cached a package patched twice.
        remove_dir_if_exists(&self.workspace.join("node_modules"));
        self.run_and_assert_patched_once(&["install", "--frozen-lockfile"]);
    }
}

/// Regression test for <https://github.com/pnpm/pnpm/issues/19318>.
#[test]
fn rebuild_keeps_the_patch_applied_once() {
    PrependPatchProject::new("").assert_rebuild_keeps_the_patch_applied_once();
}

#[test]
fn rebuild_keeps_the_patch_applied_once_with_hoisted_linker() {
    PrependPatchProject::new("nodeLinker: hoisted\n").assert_rebuild_keeps_the_patch_applied_once();
}

#[test]
fn rebuild_keeps_the_patch_applied_once_with_global_virtual_store() {
    let project = PrependPatchProject::new("");
    enable_gvs_in_workspace_yaml(&project.workspace, "");
    project.assert_rebuild_keeps_the_patch_applied_once();
}

/// Approving a build sends every package to the build phase again.
#[test]
fn approving_a_build_keeps_the_patch_applied_once() {
    let project = PrependPatchProject::new("strictDepBuilds: false\nsideEffectsCache: false\n");
    fs::write(
        project.workspace.join("package.json"),
        serde_json::json!({
            "dependencies": {
                "@pnpm.e2e/pre-and-postinstall-scripts-example": "1.0.0",
                "is-positive": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write package.json");
    project.run_and_assert_patched_once(&["install"]);

    append_workspace_yaml_key(
        &project.workspace,
        "allowBuilds",
        "\n  '@pnpm.e2e/pre-and-postinstall-scripts-example': true",
    );
    project.run_and_assert_patched_once(&["install"]);
    assert!(
        project.workspace
            .join("node_modules/@pnpm.e2e/pre-and-postinstall-scripts-example/generated-by-postinstall.js")
            .exists(),
        "the approved build must run",
    );
}

/// An install that stops after patching a package leaves no current lockfile,
/// so the next one imports the package again.
#[test]
fn install_after_an_unfinished_one_keeps_the_patch_applied_once() {
    let project = PrependPatchProject::new("sideEffectsCache: false\n");
    project.run_and_assert_patched_once(&["install"]);

    fs::remove_file(project.workspace.join("node_modules/.pnpm/lock.yaml"))
        .expect("remove the current lockfile");
    project.run_and_assert_patched_once(&["install", "--frozen-lockfile"]);
}

/// The failing build of a dependency stops a forced install after it replaced
/// the patched files and before it patched the new ones. The lockfile of the
/// install before it still records the package.
#[test]
fn rebuild_patches_a_package_a_failed_forced_install_left_unpatched() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    let patched_name = "@pnpm.e2e/has-failing-postinstall-dep";
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { patched_name: "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
    fs::create_dir_all(workspace.join("patches")).expect("create patches dir");
    fs::write(workspace.join("patches/marker.patch"), MARKER_PATCH).expect("write patch file");
    append_workspace_yaml_key(
        &workspace,
        "patchedDependencies",
        format!("\n  '{patched_name}@1.0.0': patches/marker.patch"),
    );
    append_workspace_yaml_key(&workspace, "sideEffectsCache", "false");
    append_workspace_yaml_key(
        &workspace,
        "allowBuilds",
        "\n  '@pnpm.e2e/failing-postinstall': true",
    );
    let marker = workspace
        .join("node_modules")
        .join(patched_name)
        .join("patched-marker.txt");

    pacquet(&workspace, ["install", "--ignore-scripts"]).assert().success();
    assert!(marker.exists(), "the first install must patch the package");

    pacquet(&workspace, ["install", "--force"]).assert().failure();
    assert!(!marker.exists(), "the failed install must stop before it patches the package");

    pacquet(&workspace, ["rebuild", "unrelated"]).assert().success();
    assert!(!marker.exists(), "a rebuild of another package must leave the slot for a later one");

    pacquet(&workspace, ["rebuild", patched_name]).assert().success();
    assert!(marker.exists(), "the rebuild must patch the package");

    drop((root, mock_instance));
}

/// Regression test for <https://github.com/pnpm/pnpm/issues/7565>.
///
/// Under the hoisted linker, a workspace project's dependency whose
/// version conflicts with the root's version of the same package nests a
/// copy under EACH consumer. Every copy has to carry the patch exactly
/// once, and a reinstall must not apply the patch a second time on top
/// of the copies the previous install already patched.
#[test]
fn hoisted_patch_reaches_every_workspace_projects_copy_exactly_once() {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "root",
            "version": "0.0.0",
            "private": true,
            "dependencies": {
                "is-positive": "3.1.0",
            },
        })
        .to_string(),
    )
    .expect("write root package.json");
    fs::create_dir_all(workspace.join("patches")).expect("create patches dir");
    fs::write(workspace.join("patches/is-positive@1.0.0.patch"), IS_POSITIVE_PREPEND_PATCH)
        .expect("write patch file");
    let workspace_yaml_path = workspace.join("pnpm-workspace.yaml");
    let mut workspace_yaml =
        fs::read_to_string(&workspace_yaml_path).expect("read pnpm-workspace.yaml");
    if !workspace_yaml.ends_with('\n') {
        workspace_yaml.push('\n');
    }
    workspace_yaml.push_str("packages:\n  - 'packages/*'\nnodeLinker: hoisted\n");
    workspace_yaml.push_str(
        "patchedDependencies:\n  is-positive@1.0.0: patches/is-positive@1.0.0.patch\n",
    );
    fs::write(&workspace_yaml_path, workspace_yaml).expect("write pnpm-workspace.yaml");

    for project in ["pkg-a", "pkg-b"] {
        let dir = workspace.join("packages").join(project);
        fs::create_dir_all(&dir).expect("create workspace project");
        fs::write(
            dir.join("package.json"),
            serde_json::json!({
                "name": project,
                "version": "0.0.0",
                "private": true,
                "dependencies": {
                    "is-positive": "1.0.0",
                },
            })
            .to_string(),
        )
        .expect("write project package.json");
    }

    let assert_patched_copies = |workspace: &Path| {
        for project in ["pkg-a", "pkg-b"] {
            let nested = workspace
                .join("packages")
                .join(project)
                .join("node_modules/is-positive");
            assert_eq!(
                fs::read_to_string(nested.join("package.json"))
                    .ok()
                    .and_then(|manifest| serde_json::from_str::<Value>(&manifest).ok())
                    .and_then(|manifest| manifest["version"].as_str().map(ToOwned::to_owned)),
                Some("1.0.0".to_string()),
                "expected the conflicting is-positive@1.0.0 to nest under {project}",
            );
            let index_js =
                fs::read_to_string(nested.join("index.js")).expect("read the patched index.js");
            assert_eq!(
                index_js.matches("// patched").count(),
                1,
                "the patch must reach the nested copy under {project} exactly once: {index_js}",
            );
        }
    };

    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    assert_patched_copies(&workspace);

    // A reinstall touches nothing, so it must neither lose the patch nor
    // apply it a second time.
    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    assert_patched_copies(&workspace);

    // A reinstall that restores one wiped project's copy must patch that
    // copy from pristine files and leave the surviving copy untouched.
    remove_dir_if_exists(&workspace.join("packages/pkg-a/node_modules"));
    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    assert_patched_copies(&workspace);

    drop((root, mock_instance));
}

#[test]
fn install_level_exact_version_patch_that_does_not_apply_fails() {
    assert_patch_apply_failure("is-positive@3.1.0");
}

#[test]
fn install_level_range_patch_that_does_not_apply_fails() {
    assert_patch_apply_failure("is-positive@>=3");
}

#[test]
fn install_level_name_only_patch_that_does_not_apply_fails() {
    assert_patch_apply_failure("is-positive");
}

#[test]
fn install_level_missing_patch_file_fails() {
    let (root, workspace, npmrc_info) =
        setup_configured_patch("is-positive@1.0.0", "is-positive.patch");
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::remove_file(workspace.join("patches/is-positive.patch")).expect("remove patch file");

    let output = pacquet(&workspace, ["install"]).output().expect("run install");

    assert!(!output.status.success(), "a missing patch file should fail the install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("ERR_PNPM_PATCH_NOT_FOUND"), "stderr: {stderr}");
    assert!(stderr.contains("Patch file not found"), "stderr: {stderr}");
    // miette wraps the report at the terminal width, splitting the temp path.
    let unwrapped: String = stderr
        .chars()
        .filter(|&c| !c.is_whitespace() && c != '│')
        .collect();
    assert!(unwrapped.contains("is-positive.patch"), "stderr: {stderr}");

    drop((root, mock_instance));
}

/// Install `@pnpm.e2e/gypfile-false` under `patch`, with no `allowBuilds` entry
/// for it, and report whether the install succeeded alongside its output.
fn install_gypfile_false_under_patch(patch: &str) -> (bool, String) {
    let CommandTempCwd { root, workspace, npmrc_info, .. } =
        CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "@pnpm.e2e/gypfile-false": "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
    fs::create_dir_all(workspace.join("patches")).expect("create patches dir");
    fs::write(workspace.join("patches/gypfile-false.patch"), patch)
        .expect("write the gypfile patch");
    append_workspace_yaml_key(
        &workspace,
        "patchedDependencies",
        "\n  \"@pnpm.e2e/gypfile-false@1.0.0\": patches/gypfile-false.patch",
    );

    let output = pacquet(&workspace, ["install"]).output().expect("run install");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    eprintln!("install:\n{combined}");

    drop((root, mock_instance));
    (output.status.success(), combined)
}

/// A package can ship a `binding.gyp` *and* `gypfile: false`, which leaves it
/// build-free. A patch that drops the opt-out puts that `binding.gyp` back in
/// scope, so the build it enables needs approval like any other. The
/// `binding.gyp` is one the package already had rather than one the patch wrote,
/// so the preview has to answer for the whole patched package.
#[test]
fn install_level_patch_that_drops_gypfile_false_asks_for_approval() {
    let (succeeded, output) = install_gypfile_false_under_patch(GYPFILE_FALSE_REMOVAL_PATCH);

    assert!(!succeeded, "an unapproved native build must fail the install");
    assert!(
        output.contains("ERR_PNPM_IGNORED_BUILDS"),
        "expected the patched package to be reported as an ignored build; got:\n{output}",
    );
}

/// Deleting the manifest takes the opt-out with it, and a `binding.gyp` no
/// manifest speaks for is build work.
#[test]
fn install_level_patch_that_deletes_the_manifest_asks_for_approval() {
    let (succeeded, output) = install_gypfile_false_under_patch(MANIFEST_DELETION_PATCH);

    assert!(!succeeded, "an unapproved native build must fail the install");
    assert!(
        output.contains("ERR_PNPM_IGNORED_BUILDS"),
        "expected the patched package to be reported as an ignored build; got:\n{output}",
    );
}

/// The mirror of [`install_level_patch_that_drops_gypfile_false_asks_for_approval`]:
/// a patch that takes the `binding.gyp` away along with the opt-out leaves
/// nothing to build, so the install must not stop for an approval.
#[test]
fn install_level_patch_that_drops_gypfile_false_and_its_binding_gyp_needs_no_approval() {
    let (succeeded, output) = install_gypfile_false_under_patch(&format!(
        "{GYPFILE_FALSE_REMOVAL_PATCH}{BINDING_GYP_DELETION_HUNK}",
    ));

    assert!(succeeded, "the patched package has no build to approve:\n{output}");
    assert!(
        !output.contains("ERR_PNPM_IGNORED_BUILDS"),
        "a deleted binding.gyp must not hold the install for approval; got:\n{output}",
    );
}

#[test]
fn an_install_repairs_stale_patch_hash_dep_paths() {
    let (root, workspace, npmrc_info) =
        setup_configured_patch("is-positive@1.0.0", "is-positive@1.0.0.patch");
    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    save_wanted_lockfile_as_v9(&workspace);

    let patch_hash = patch_file_hash(&workspace, "is-positive@1.0.0.patch");
    rewrite_patch_hash_segments(&workspace, &patch_hash, STALE_PATCH_HASH_SEGMENT);

    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();

    let snapshots = snapshot_keys(&read_wanted_lockfile(&workspace));
    assert!(
        snapshots.contains(&format!("is-positive@1.0.0(patch_hash={patch_hash})")),
        "the install must rewrite the stale segments: {snapshots:?}",
    );
    let installed = read_installed_index(&workspace);
    assert!(installed.contains("// patched"), "installed: {installed}");

    drop((root, npmrc_info)); // cleanup
}

#[test]
fn a_frozen_install_rejects_stale_patch_hash_dep_paths() {
    let (root, workspace, npmrc_info) =
        setup_configured_patch("is-positive@1.0.0", "is-positive@1.0.0.patch");
    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    save_wanted_lockfile_as_v9(&workspace);

    let patch_hash = patch_file_hash(&workspace, "is-positive@1.0.0.patch");
    rewrite_patch_hash_segments(&workspace, &patch_hash, STALE_PATCH_HASH_SEGMENT);

    let output = pacquet(&workspace, ["install", "--frozen-lockfile", "--reporter=silent"])
        .output()
        .expect("run the frozen install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "the frozen install should fail: {stderr}");
    assert!(
        stderr.contains("ERR_PNPM_INCONSISTENT_PATCH_HASH"),
        "the frozen install should name the inconsistency: {stderr}",
    );

    drop((root, npmrc_info)); // cleanup
}

#[test]
fn a_frozen_install_rejects_dep_paths_missing_their_patch_hash() {
    let (root, workspace, npmrc_info) =
        setup_configured_patch("is-positive@1.0.0", "is-positive@1.0.0.patch");
    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    save_wanted_lockfile_as_v9(&workspace);

    let patch_hash = patch_file_hash(&workspace, "is-positive@1.0.0.patch");
    rewrite_patch_hash_segments(&workspace, &patch_hash, "");

    let output = pacquet(&workspace, ["install", "--frozen-lockfile", "--reporter=silent"])
        .output()
        .expect("run the frozen install");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "the frozen install should fail: {stderr}");
    assert!(
        stderr.contains("ERR_PNPM_INCONSISTENT_PATCH_HASH"),
        "the frozen install should name the inconsistency: {stderr}",
    );

    drop((root, npmrc_info)); // cleanup
}

/// The wanted and current lockfiles are rewritten alike, as an install by a
/// pnpm without this check leaves them, so only the patch-hash check can
/// tell the manifest's content check that anything is wrong.
#[cfg(unix)]
#[test]
fn verify_deps_before_run_rejects_stale_patch_hash_dep_paths() {
    let (root, workspace, npmrc_info) =
        setup_configured_patch("is-positive@1.0.0", "is-positive@1.0.0.patch");
    pacquet(&workspace, ["install", "--reporter=silent"]).assert().success();
    save_wanted_lockfile_as_v9(&workspace);

    let patch_hash = patch_file_hash(&workspace, "is-positive@1.0.0.patch");
    rewrite_patch_hash_segments(&workspace, &patch_hash, STALE_PATCH_HASH_SEGMENT);
    rewrite_lockfile_patch_hash_segments(
        &workspace.join("node_modules/.pnpm/lock.yaml"),
        &patch_hash,
        STALE_PATCH_HASH_SEGMENT,
    );
    let marker = workspace.join("marker.txt");
    let manifest = serde_json::json!({
        "dependencies": { "is-positive": "1.0.0" },
        "scripts": { "hello": format!(r#"touch "{}""#, marker.display()) },
    });
    fs::write(workspace.join("package.json"), manifest.to_string()).expect("write package.json");
    bump_mtime(&workspace.join("package.json"));

    let output = pacquet(&workspace, ["--config.verify-deps-before-run=error", "run", "hello"])
        .output()
        .expect("run the script");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "the pre-run check should fail: {stderr}");
    assert!(
        stderr.contains("ERR_PNPM_VERIFY_DEPS_BEFORE_RUN") && stderr.contains("patch hashes"),
        "the pre-run check should name the stale patch hashes: {stderr}",
    );
    assert!(!marker.exists(), "the script must not run");

    drop((root, npmrc_info)); // cleanup
}
