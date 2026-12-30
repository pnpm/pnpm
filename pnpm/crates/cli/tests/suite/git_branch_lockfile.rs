pub use _utils::*;

use crate::_utils;

use assert_cmd::prelude::*;
use command_extra::CommandExtra;
use pnpm_testing_utils_registry::bin::{
    AddMockedRegistry,
    CommandTempCwd,
};
use std::{
    fs,
    path::Path,
};

fn set_branch(workspace: &Path, branch: &str) {
    let git_dir = workspace.join(".git");
    fs::create_dir_all(&git_dir).expect("create .git");
    fs::write(git_dir.join("HEAD"), format!("ref: refs/heads/{branch}\n"))
        .expect("write .git/HEAD");
}

fn write_dependencies(workspace: &Path, dependencies: &serde_json::Value) {
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": dependencies }).to_string(),
    )
    .expect("write package.json");
}

#[test]
fn git_branch_lockfile_writes_the_lockfile_of_the_current_branch() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    set_branch(&workspace, "feature/Login");
    append_workspace_yaml_key(&workspace, "gitBranchLockfile", true);
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));

    pacquet
        .with_arg("install")
        .assert()
        .success();

    assert!(
        workspace.join("pnpm-lock.feature!login.yaml").exists(),
        "the branch lockfile is written under the sanitized branch name",
    );
    assert!(
        !workspace.join("pnpm-lock.yaml").exists(),
        "the shared lockfile is left for the branches that have no lockfile of their own",
    );

    drop((root, mock_instance));
}

#[test]
fn store_status_checks_packages_only_in_the_current_branch_lockfile() {
    let CommandTempCwd {
        pacquet,
        workspace,
        root: _root,
        npmrc_info: _registry,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    set_branch(&workspace, "feature/work");
    write_dependencies(&workspace, &serde_json::json!({}));
    pacquet
        .with_arg("install")
        .assert()
        .success();

    append_workspace_yaml_key(&workspace, "gitBranchLockfile", true);
    pnpm_in(&workspace)
        .with_args(["add", "is-odd@3.0.1"])
        .assert()
        .success();
    let status = || {
        pnpm_in(&workspace)
            .with_args(["store", "status"])
            .assert()
    };
    status().success();

    let replacement = workspace.join("change.js");
    fs::write(&replacement, "module.exports = 43").unwrap();
    fs::rename(replacement, workspace.join("node_modules/is-odd/index.js")).unwrap();

    let modified = status().code(1);
    let stderr = String::from_utf8_lossy(&modified.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_MODIFIED_DEPENDENCY"), "{stderr}");
    assert!(stderr.contains("is-odd@3.0.1"), "{stderr}");

    set_branch(&workspace, "main");
    append_workspace_yaml_key(&workspace, "mergeGitBranchLockfilesBranchPattern", "[main]");
    status().success();
}

#[test]
fn why_reads_the_current_branch_lockfile_when_nothing_is_installed() {
    let CommandTempCwd {
        pacquet,
        workspace,
        root: _root,
        npmrc_info: _registry,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    set_branch(&workspace, "feature/work");
    write_dependencies(&workspace, &serde_json::json!({}));
    pacquet
        .with_args(["install", "--lockfile-only"])
        .assert()
        .success();
    append_workspace_yaml_key(&workspace, "gitBranchLockfile", true);
    pnpm_in(&workspace)
        .with_args(["add", "--lockfile-only", "is-odd@3.0.1"])
        .assert()
        .success();
    assert!(!workspace.join("node_modules").exists());

    let why = pnpm_in(&workspace)
        .with_args(["why", "is-number"])
        .assert()
        .success();
    let stdout = String::from_utf8_lossy(&why.get_output().stdout);
    assert!(stdout.contains("is-odd@3.0.1"), "{stdout}");
}

/// A branch installs for the first time against whatever the shared
/// lockfile already resolved, rather than from nothing.
#[test]
fn a_branch_without_a_lockfile_starts_from_the_shared_one() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    set_branch(&workspace, "main");
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));
    pacquet
        .with_arg("install")
        .assert()
        .success();
    let shared = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(shared.contains("@pnpm.e2e/foo@1.0.0"));

    set_branch(&workspace, "other");
    append_workspace_yaml_key(&workspace, "gitBranchLockfile", true);
    write_dependencies(
        &workspace,
        &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0", "@pnpm.e2e/bar": "100.0.0" }),
    );
    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();

    let branch_lockfile =
        fs::read_to_string(workspace.join("pnpm-lock.other.yaml")).expect("read branch lockfile");
    assert!(branch_lockfile.contains("@pnpm.e2e/foo@1.0.0"), "{branch_lockfile}");
    assert!(branch_lockfile.contains("@pnpm.e2e/bar@100.0.0"), "{branch_lockfile}");
    assert_eq!(
        fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("re-read pnpm-lock.yaml"),
        shared,
        "the branch install leaves the shared lockfile alone",
    );

    drop((root, mock_instance));
}

#[test]
fn merging_folds_the_branch_lockfiles_into_the_shared_one_and_deletes_them() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    set_branch(&workspace, "main");
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));
    pacquet
        .with_arg("install")
        .assert()
        .success();

    set_branch(&workspace, "other");
    append_workspace_yaml_key(&workspace, "gitBranchLockfile", true);
    write_dependencies(
        &workspace,
        &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0", "@pnpm.e2e/bar": "100.0.0" }),
    );
    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();
    assert!(workspace.join("pnpm-lock.other.yaml").exists());

    set_branch(&workspace, "main");
    pnpm_in(&workspace)
        .with_args(["install", "--merge-git-branch-lockfiles"])
        .assert()
        .success();

    assert!(
        !workspace.join("pnpm-lock.other.yaml").exists(),
        "the merged branch lockfiles are deleted",
    );
    let shared = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(shared.contains("@pnpm.e2e/bar@100.0.0"), "{shared}");

    drop((root, mock_instance));
}

/// The branch pattern saves the mainline branches from passing
/// `--merge-git-branch-lockfiles` by hand.
#[test]
fn the_branch_pattern_merges_without_the_flag() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    set_branch(&workspace, "main");
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));
    pacquet
        .with_arg("install")
        .assert()
        .success();

    set_branch(&workspace, "other");
    append_workspace_yaml_key(&workspace, "gitBranchLockfile", true);
    write_dependencies(
        &workspace,
        &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0", "@pnpm.e2e/bar": "100.0.0" }),
    );
    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();

    set_branch(&workspace, "main");
    append_workspace_yaml_key(&workspace, "mergeGitBranchLockfilesBranchPattern", "[main]");
    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();

    assert!(!workspace.join("pnpm-lock.other.yaml").exists());
    let shared = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(shared.contains("@pnpm.e2e/bar@100.0.0"), "{shared}");

    drop((root, mock_instance));
}

/// Merging is what makes the branch lockfiles disposable, and it needs a
/// lockfile to merge into. With lockfile handling off nothing reads them,
/// so deleting them would drop resolutions no file is left holding.
#[test]
fn merging_keeps_the_branch_lockfiles_when_lockfiles_are_disabled() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    set_branch(&workspace, "other");
    append_workspace_yaml_key(&workspace, "gitBranchLockfile", true);
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));
    pacquet
        .with_arg("install")
        .assert()
        .success();
    let branch_lockfile = workspace.join("pnpm-lock.other.yaml");
    let before = fs::read_to_string(&branch_lockfile).expect("read branch lockfile");

    set_branch(&workspace, "main");
    append_workspace_yaml_key(&workspace, "lockfile", false);
    pnpm_in(&workspace)
        .with_args(["install", "--merge-git-branch-lockfiles"])
        .assert()
        .success();

    assert_eq!(
        fs::read_to_string(&branch_lockfile).expect("re-read branch lockfile"),
        before,
        "an install that never reads a lockfile must not delete the branch lockfiles",
    );

    drop((root, mock_instance));
}

/// `dedupe --check` reports what a dedupe would change and takes its
/// lockfile back afterwards, so the merge it ran never reaches disk, and
/// the branch lockfiles it merged from have to survive it.
#[test]
fn merging_keeps_the_branch_lockfiles_on_a_check_only_dedupe() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    set_branch(&workspace, "main");
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));
    pacquet
        .with_arg("install")
        .assert()
        .success();

    let branch_lockfile = workspace.join("pnpm-lock.other.yaml");
    fs::write(&branch_lockfile, "lockfileVersion: '9.0'\n").unwrap();
    append_workspace_yaml_key(&workspace, "mergeGitBranchLockfiles", true);

    pnpm_in(&workspace)
        .with_args(["dedupe", "--check"])
        .assert()
        .success();

    assert!(
        branch_lockfile.exists(),
        "a check-only run takes its lockfile back, so it cannot have merged them",
    );

    drop((root, mock_instance));
}

/// The merge unions the two lockfiles' keys, so a dependency the main
/// branch dropped after the branch lockfile was written comes back in
/// the merged result. `--frozen-lockfile` never resolves, so nothing
/// else takes it out again before the freshness check sees it.
#[test]
fn merging_drops_a_dependency_the_manifest_no_longer_declares() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "autoDedupe", false);

    let write_manifest = |dependencies: serde_json::Value| {
        fs::write(
            workspace.join("package.json"),
            serde_json::json!({
                "dependencies": dependencies,
                "peerDependencies": { "@pnpm.e2e/bar": "100.0.0" },
            })
            .to_string(),
        )
        .expect("write package.json");
    };

    set_branch(&workspace, "main");
    write_manifest(serde_json::json!({ "@pnpm.e2e/foo": "1.0.0", "@pnpm.e2e/qar": "100.0.0" }));
    pacquet
        .with_arg("install")
        .assert()
        .success();

    // What the other branch last resolved, taken before `qar` was dropped.
    let branch_lockfile = workspace.join("pnpm-lock.other.yaml");
    fs::copy(workspace.join("pnpm-lock.yaml"), &branch_lockfile).expect("seed a branch lockfile");

    write_manifest(serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));
    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();

    pnpm_in(&workspace)
        .with_args(["install", "--merge-git-branch-lockfiles", "--frozen-lockfile"])
        .assert()
        .success();

    assert!(!branch_lockfile.exists(), "the merged branch lockfile is deleted");
    let shared = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(!shared.contains("@pnpm.e2e/qar"), "{shared}");
    assert!(
        shared.contains("@pnpm.e2e/bar@100.0.0"),
        "the auto-installed peer is still declared, so it survives: {shared}",
    );

    drop((root, mock_instance));
}

/// Reconciling the fold against the manifests must not double as a repair
/// for an ordinary stale lockfile: `mergeGitBranchLockfilesBranchPattern`
/// leaves merge mode on for every install on a matched branch, so a frozen
/// install there still has to report drift the fold did not introduce.
///
/// A branch lockfile that is absent, empty, or carries no lockfile
/// document all fold nothing in, and each has to reach the same verdict.
#[test]
fn merging_with_nothing_to_merge_still_rejects_an_outdated_lockfile() {
    for branch_lockfile_content in [None, Some(""), Some("lockfileVersion: '9.0'\n")] {
        let CommandTempCwd {
            pacquet,
            root,
            workspace,
            npmrc_info,
            ..
        } = CommandTempCwd::init().add_mocked_registry();
        let AddMockedRegistry { mock_instance, .. } = npmrc_info;

        set_branch(&workspace, "main");
        write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));
        pacquet
            .with_arg("install")
            .assert()
            .success();

        // The manifest drops the dependency without the lockfile being
        // updated, and nothing gets folded in to explain the leftover entry.
        write_dependencies(&workspace, &serde_json::json!({}));
        if let Some(content) = branch_lockfile_content {
            fs::write(workspace.join("pnpm-lock.other.yaml"), content)
                .expect("write branch lockfile");
        }

        let assert = pnpm_in(&workspace)
            .with_args(["install", "--merge-git-branch-lockfiles", "--frozen-lockfile"])
            .assert()
            .failure();
        let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
        eprintln!("STDERR:\n{stderr}\n");
        assert!(
            stderr.contains("ERR_PNPM_OUTDATED_LOCKFILE"),
            "branch lockfile {branch_lockfile_content:?} folds nothing in, \
             so the drift must still be reported; got:\n{stderr}",
        );

        drop((root, mock_instance));
    }
}

fn git(work: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .with_args(args)
        .with_current_dir(work)
        .with_env("GIT_AUTHOR_NAME", "test")
        .with_env("GIT_AUTHOR_EMAIL", "test@example.com")
        .with_env("GIT_COMMITTER_NAME", "test")
        .with_env("GIT_COMMITTER_EMAIL", "test@example.com")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed");
}

/// A detached HEAD names no branch, but the checked-out commit still
/// belongs to the branches whose history includes it. A frozen install at
/// a branch tip must read that branch's lockfile instead of failing on the
/// absent shared one (pnpm/pnpm#7672).
#[test]
fn a_detached_head_reads_the_lockfile_of_the_branch_containing_the_commit() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    git(&workspace, &["init", "-q", "-b", "main", "--template="]);
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));
    append_workspace_yaml_key(&workspace, "gitBranchLockfile", true);
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-qm", "main"]);

    git(&workspace, &["checkout", "-qb", "feature"]);
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.2.0" }));
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-qm", "feature"]);

    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert!(
        workspace.join("pnpm-lock.feature.yaml").exists(),
        "the branch install writes the branch lockfile",
    );

    git(&workspace, &["checkout", "-q", "--detach"]);

    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(
        !workspace.join("pnpm-lock.yaml").exists(),
        "the shared lockfile stays unwritten on a detached frozen install",
    );

    drop((root, mock_instance));
}

/// A CI checkout of a commit SHA usually has no local branch, only the
/// remote-tracking ref it fetched. That ref names the branch whose lockfile
/// the frozen install reads.
#[test]
fn a_detached_head_reads_the_lockfile_of_the_remote_tracking_branch_containing_the_commit() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    git(&workspace, &["init", "-q", "-b", "main", "--template="]);
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));
    append_workspace_yaml_key(&workspace, "gitBranchLockfile", true);
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-qm", "main"]);

    git(&workspace, &["checkout", "-qb", "feature"]);
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.2.0" }));
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-qm", "feature"]);

    pacquet
        .with_arg("install")
        .assert()
        .success();
    assert!(
        workspace.join("pnpm-lock.feature.yaml").exists(),
        "the branch install writes the branch lockfile",
    );

    git(&workspace, &["update-ref", "refs/remotes/origin/feature", "HEAD"]);
    git(&workspace, &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/feature"]);
    git(&workspace, &["checkout", "-q", "--detach"]);
    git(&workspace, &["branch", "-q", "-D", "feature"]);

    pnpm_in(&workspace)
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .success();
    assert!(
        !workspace.join("pnpm-lock.yaml").exists(),
        "the shared lockfile stays unwritten on a detached frozen install",
    );

    drop((root, mock_instance));
}

/// A detached HEAD whose commit belongs to branches that have no lockfile
/// of their own leaves the read nothing to fall back to, and the frozen
/// install still reports the absent shared one.
#[test]
fn a_detached_head_without_branch_lockfiles_still_fails_a_frozen_install() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;

    git(&workspace, &["init", "-q", "-b", "main", "--template="]);
    write_dependencies(&workspace, &serde_json::json!({ "@pnpm.e2e/foo": "1.0.0" }));
    append_workspace_yaml_key(&workspace, "gitBranchLockfile", true);
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-qm", "main"]);
    git(&workspace, &["checkout", "-q", "--detach"]);

    let assert = pacquet
        .with_args(["install", "--frozen-lockfile"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr);
    assert!(
        stderr.contains("ERR_PNPM_NO_LOCKFILE"),
        "a detached HEAD with no containing branch keeps the failure; got:\n{stderr}",
    );

    drop((root, mock_instance));
}

/// A merged lockfile drops `autoDedupe: true`, because merging can bring
/// back versions that deduplication removed. A frozen install cannot
/// deduplicate it, and a regular install does.
#[test]
fn merging_under_auto_dedupe_needs_a_resolving_install() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    set_branch(&workspace, "main");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({ "dependencies": { "@pnpm.e2e/foo": "1.0.0" } }).to_string(),
    )
    .expect("write package.json");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    let branch_lockfile = workspace.join("pnpm-lock.feature.yaml");
    fs::copy(workspace.join("pnpm-lock.yaml"), &branch_lockfile).expect("copy branch lockfile");

    let frozen = pnpm_in(&workspace)
        .with_args(["install", "--merge-git-branch-lockfiles", "--frozen-lockfile"])
        .assert()
        .failure();
    let stderr = String::from_utf8_lossy(&frozen.get_output().stderr);
    assert!(stderr.contains("ERR_PNPM_LOCKFILE_CONFIG_MISMATCH"), "{stderr}");
    assert!(stderr.contains("settings.autoDedupe"), "{stderr}");

    pnpm_in(&workspace)
        .with_args(["install", "--merge-git-branch-lockfiles"])
        .assert()
        .success();
    assert!(!branch_lockfile.exists(), "the merged branch lockfile is deleted");
    let shared = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(shared.contains(r#""autoDedupe": true"#), "{shared}");

    drop((root, mock_instance));
}

#[test]
fn merging_preserves_importer_publish_config_and_dependencies_meta_on_frozen_install() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "autoDedupe", false);

    set_branch(&workspace, "main");
    fs::create_dir_all(workspace.join("local-dep")).expect("create local-dep");
    fs::create_dir_all(workspace.join("dist")).expect("create dist");
    fs::write(
        workspace.join("local-dep/package.json"),
        serde_json::json!({ "name": "local-dep", "version": "1.0.0" }).to_string(),
    )
    .expect("write local-dep/package.json");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "my-app",
            "version": "1.0.0",
            "publishConfig": {
                "directory": "dist",
                "linkDirectory": false,
            },
            "dependencies": {
                "local-dep": "file:./local-dep",
                "@pnpm.e2e/foo": "1.0.0",
            },
            "dependenciesMeta": {
                "local-dep": {
                    "injected": true,
                },
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let branch_lockfile = workspace.join("pnpm-lock.feature.yaml");
    fs::copy(workspace.join("pnpm-lock.yaml"), &branch_lockfile).expect("copy branch lockfile");

    pnpm_in(&workspace)
        .with_args(["install", "--merge-git-branch-lockfiles", "--frozen-lockfile"])
        .assert()
        .success();

    assert!(!branch_lockfile.exists(), "the merged branch lockfile is deleted");
    let shared = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(shared.contains(r#""publishDirectory": "dist""#), "{shared}");
    assert!(shared.contains(r#""linkDirectory": false"#), "{shared}");
    assert!(shared.contains(r#""injected": true"#), "{shared}");

    drop((root, mock_instance));
}

#[test]
fn merging_drops_removed_importer_publish_config_and_dependencies_meta_on_frozen_install() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "autoDedupe", false);

    set_branch(&workspace, "main");
    fs::create_dir_all(workspace.join("local-dep")).expect("create local-dep");
    fs::create_dir_all(workspace.join("dist")).expect("create dist");
    fs::write(
        workspace.join("local-dep/package.json"),
        serde_json::json!({ "name": "local-dep", "version": "1.0.0" }).to_string(),
    )
    .expect("write local-dep/package.json");
    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "my-app",
            "version": "1.0.0",
            "publishConfig": {
                "directory": "dist",
                "linkDirectory": false,
            },
            "dependencies": {
                "local-dep": "file:./local-dep",
                "@pnpm.e2e/foo": "1.0.0",
            },
            "dependenciesMeta": {
                "local-dep": {
                    "injected": true,
                },
            },
        })
        .to_string(),
    )
    .expect("write package.json");

    pacquet
        .with_arg("install")
        .assert()
        .success();

    let branch_lockfile = workspace.join("pnpm-lock.feature.yaml");
    fs::copy(workspace.join("pnpm-lock.yaml"), &branch_lockfile).expect("seed branch lockfile");

    fs::write(
        workspace.join("package.json"),
        serde_json::json!({
            "name": "my-app",
            "version": "1.0.0",
            "dependencies": {
                "@pnpm.e2e/foo": "1.0.0",
            },
        })
        .to_string(),
    )
    .expect("write updated package.json");

    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();

    pnpm_in(&workspace)
        .with_args(["install", "--merge-git-branch-lockfiles", "--frozen-lockfile"])
        .assert()
        .success();

    assert!(!branch_lockfile.exists(), "the merged branch lockfile is deleted");
    let shared = fs::read_to_string(workspace.join("pnpm-lock.yaml")).expect("read pnpm-lock.yaml");
    assert!(!shared.contains("publishDirectory"), "{shared}");
    assert!(!shared.contains("linkDirectory"), "{shared}");
    assert!(!shared.contains("dependenciesMeta"), "{shared}");
    assert!(!shared.contains("local-dep"), "{shared}");

    drop((root, mock_instance));
}

#[test]
fn merging_reconciles_injected_and_link_resolutions_across_stale_branch_lockfiles() {
    let CommandTempCwd {
        pacquet,
        root,
        workspace,
        npmrc_info,
        ..
    } = CommandTempCwd::init().add_mocked_registry();
    let AddMockedRegistry { mock_instance, .. } = npmrc_info;
    append_workspace_yaml_key(&workspace, "autoDedupe", false);

    set_branch(&workspace, "main");
    append_workspace_yaml_key(&workspace, "packages", "['app', 'local-dep']");
    append_workspace_yaml_key(&workspace, "dedupeInjectedDeps", false);
    fs::create_dir_all(workspace.join("app")).expect("create app");
    fs::create_dir_all(workspace.join("local-dep")).expect("create local-dep");
    fs::write(workspace.join("package.json"), "{}").expect("write root package.json");
    fs::write(
        workspace.join("local-dep/package.json"),
        serde_json::json!({ "name": "local-dep", "version": "1.0.0" }).to_string(),
    )
    .expect("write local-dep/package.json");
    fs::write(workspace.join("local-dep/index.js"), "module.exports = 1\n")
        .expect("write local-dep/index.js");

    let linked_app = serde_json::json!({
        "name": "app",
        "version": "1.0.0",
        "dependencies": { "local-dep": "workspace:*" },
    });
    let injected_app = serde_json::json!({
        "name": "app",
        "version": "1.0.0",
        "dependencies": { "local-dep": "workspace:*" },
        "dependenciesMeta": { "local-dep": { "injected": true } },
    });

    // Case 1: feature branch resolved link:../local-dep before main enabled injected: true.
    fs::write(workspace.join("app/package.json"), linked_app.to_string())
        .expect("write linked app");
    pacquet
        .with_arg("install")
        .assert()
        .success();
    let branch_lockfile = workspace.join("pnpm-lock.feature.yaml");
    fs::copy(workspace.join("pnpm-lock.yaml"), &branch_lockfile).expect("seed feature lockfile");

    fs::write(workspace.join("app/package.json"), injected_app.to_string())
        .expect("write injected app");
    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let _ = fs::remove_dir_all(workspace.join("node_modules"));
    let _ = fs::remove_dir_all(workspace.join("app/node_modules"));

    pnpm_in(&workspace)
        .with_args(["install", "--merge-git-branch-lockfiles", "--frozen-lockfile"])
        .assert()
        .success();
    assert_ne!(
        fs::canonicalize(workspace.join("app/node_modules/local-dep")).expect("installed dep"),
        fs::canonicalize(workspace.join("local-dep")).expect("source dep"),
    );

    // Case 2: feature branch had injected: true (file:local-dep) before main reverted to link:.
    fs::copy(workspace.join("pnpm-lock.yaml"), &branch_lockfile).expect("seed injected lockfile");
    fs::write(workspace.join("app/package.json"), linked_app.to_string())
        .expect("write linked app again");
    pnpm_in(&workspace)
        .with_arg("install")
        .assert()
        .success();
    let _ = fs::remove_dir_all(workspace.join("node_modules"));
    let _ = fs::remove_dir_all(workspace.join("app/node_modules"));

    pnpm_in(&workspace)
        .with_args(["install", "--merge-git-branch-lockfiles", "--frozen-lockfile"])
        .assert()
        .success();
    assert_eq!(
        fs::canonicalize(workspace.join("app/node_modules/local-dep")).expect("installed link"),
        fs::canonicalize(workspace.join("local-dep")).expect("source dep"),
    );

    drop((root, mock_instance));
}
