use super::{
    super::{
        check_optimistic_repeat_install,
        deps_status::{
            RunDepsStatus,
            check_deps_status_before_run,
        },
        freshness::InputDrift,
    },
    FOO_LOCKFILE,
    FOO_LOCKFILE_WITHOUT_PACKAGES,
    FOO_MANIFEST,
    backdate_validated_files,
    check,
    check_with_lockfile,
    check_workspace,
    content_check_decision,
    date_lockfile_after,
    isolated_included,
    lockfile_mtime_after,
    record_test_workspace_state,
    recorded_timestamp,
    setup_content_check_project,
    setup_fresh_install,
    setup_fresh_install_with_config,
    single_project_deps_status,
    validate_existing_files,
    write_bare_tarball_lockfile,
    write_state,
};
use crate::install_state::{
    Decision,
    OptimisticRepeatInstallCheck,
    settings::current_settings,
    timestamps::{
        FileMtime,
        lockfile_modified_since,
        modified_at_or_after,
    },
};
use pnpm_config::Config;
use pnpm_lockfile::{
    LazyLockfile,
    Lockfile,
    MaybeLazyLockfile,
};
use pnpm_package_manifest::PackageManifest;
use pnpm_testing_utils_registry::fs::{
    MTIME_STEP_MS,
    set_mtime_ms,
};
use pnpm_workspace_state::{
    LocalDependencies,
    ProjectEntry,
    load_workspace_state,
    update_workspace_state,
};
use std::{
    collections::BTreeMap,
    fs,
};
use tempfile::tempdir;

#[test]
fn verifies_a_bare_tarball_when_the_lockfile_records_a_local_resolution() {
    let (dir, config, manifest) = setup_fresh_install(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        r#""dependencies":{"tar":"dependency.tgz"}"#,
    );
    let tarball = dir.path().join("dependency.tgz");
    fs::write(&tarball, b"original").expect("write bare tarball");
    let lockfile = write_bare_tarball_lockfile(dir.path(), &config.install_state_dir, b"original");
    validate_existing_files(dir.path());

    let unchanged = check_with_lockfile(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
        &lockfile,
    );
    assert_eq!(unchanged, Decision::UpToDate);

    fs::write(&tarball, b"repacked").expect("repack bare tarball");
    let changed = check_with_lockfile(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
        &lockfile,
    );
    assert!(
        matches!(changed, Decision::Skipped { reason } if reason.contains("local file dependency")),
    );
}
/// Drift in `excludeLinksFromLockfile` invalidates the cached state.
/// pnpm resolves it to a concrete `false` default and records it, so
/// pacquet must record and compare it too; otherwise pnpm's all-key
/// freshness check reports drift on every command after a pacquet
/// install.
#[test]
fn returns_skipped_when_exclude_links_from_lockfile_drifts() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let manifest_path = workspace_root.join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    let manifest = PackageManifest::from_path(manifest_path).unwrap();

    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    fs::create_dir_all(&config.modules_dir).unwrap();
    config.exclude_links_from_lockfile = true;
    let config = config.leak();

    let mut stale_config = Config::new();
    stale_config.modules_dir = config.modules_dir.clone();
    stale_config.exclude_links_from_lockfile = false;
    let stale_settings = current_settings(
        &stale_config,
        pnpm_config::NodeLinker::Isolated,
        isolated_included(),
        None,
    );
    let mut projects = BTreeMap::new();
    projects.insert(
        workspace_root.to_string_lossy().into_owned(),
        ProjectEntry {
            name: Some("root".into()),
            version: Some("1.0.0".into()),
            has_modules_dir: false,
        },
    );
    write_state(workspace_root, backdate_validated_files(workspace_root), stale_settings, projects);

    let decision = check(
        workspace_root,
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(workspace_root.to_path_buf(), &manifest)],
    );
    assert!(matches!(decision, Decision::Skipped { reason } if reason.contains("settings")));
}
/// Regression: a single-project install with `node_modules` present
/// but no `pnpm-lock.yaml` on disk must NOT short-circuit. The
/// single-project branch raises `RUN_CHECK_DEPS_LOCKFILE_NOT_FOUND`,
/// which resolves to not-up-to-date. Without this gate, pacquet's fast
/// path fires whenever the workspace-state file and manifests agree
/// (independent of whether the lockfile exists) which silently turns
/// the `cache+node_modules` and `node_modules`-only benchmark
/// scenarios into a 35 ms no-op.
#[test]
fn returns_skipped_when_lockfile_missing_in_single_project_mode() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");

    // `setup_fresh_install` seeds `pnpm-lock.yaml` for happy-path
    // tests; delete it here so this test exercises the missing-
    // lockfile branch.
    fs::remove_file(dir.path().join(Lockfile::FILE_NAME)).expect("remove seeded lockfile");

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("wanted lockfile")),
        "expected Skipped(wanted lockfile missing), got {decision:?}",
    );
}
/// Workspace installs do NOT require `pnpm-lock.yaml` on disk for
/// the fast path, the workspace branch reports up to date purely off
/// the per-manifest mtime check without any wanted-lockfile probe (its
/// merge-conflict scan silently `continue`s on ENOENT). Pacquet must
/// match that polarity so a workspace install state file written by
/// either tool round-trips through the other.
#[test]
fn returns_up_to_date_in_workspace_mode_without_lockfile() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");

    // Same seeded state as the happy path, but the lockfile gets
    // wiped first, the workspace branch shouldn't care.
    fs::remove_file(dir.path().join(Lockfile::FILE_NAME)).expect("remove seeded lockfile");

    let decision = check_optimistic_repeat_install(&OptimisticRepeatInstallCheck {
        workspace_root: dir.path(),
        config,
        project_manifests: crate::DeclaredManifests::new(&[(dir.path().to_path_buf(), &manifest)]),
        is_workspace_install: true,
        lockfile: MaybeLazyLockfile::Loaded(None),
        catalogs: &BTreeMap::default(),
        layout: crate::RepeatInstallLayout {
            node_linker: pnpm_config::NodeLinker::Isolated,
            included: isolated_included(),
            supported_architectures: None,
        },
        manifests: crate::RepeatInstallManifests::ON_DISK,
    });
    assert_eq!(decision, Decision::UpToDate);
}
#[test]
fn returns_skipped_when_wanted_lockfile_has_merge_conflict_markers() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    fs::write(
        dir.path().join(Lockfile::FILE_NAME),
        "<<<<<<< ours\nlockfileVersion: '9.0'\n=======\nlockfileVersion: '10.0'\n>>>>>>> theirs\n",
    )
    .expect("write conflicted lockfile");

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );

    assert!(matches!(decision, Decision::Skipped { reason } if reason.contains("conflict")));
}
#[test]
fn run_status_reports_wanted_lockfile_merge_conflicts() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    fs::write(
        dir.path().join(Lockfile::FILE_NAME),
        "<<<<<<< ours\nlockfileVersion: '9.0'\n=======\nlockfileVersion: '10.0'\n>>>>>>> theirs\n",
    )
    .expect("write conflicted lockfile");
    let state = load_workspace_state(dir.path()).expect("load workspace state").unwrap();

    let status = check_deps_status_before_run(
        &OptimisticRepeatInstallCheck {
            workspace_root: dir.path(),
            config,
            project_manifests: crate::DeclaredManifests::new(&[(
                dir.path().to_path_buf(),
                &manifest,
            )]),
            is_workspace_install: false,
            lockfile: MaybeLazyLockfile::Loaded(None),
            catalogs: &BTreeMap::default(),
            layout: crate::RepeatInstallLayout {
                node_linker: pnpm_config::NodeLinker::Isolated,
                included: isolated_included(),
                supported_architectures: None,
            },
            manifests: crate::RepeatInstallManifests::ON_DISK,
        },
        &state,
        &[],
    );

    assert!(matches!(
        status,
        RunDepsStatus::Outdated { issue, .. }
            if issue == format!("The lockfile in {} has merge conflicts", dir.path().display()),
    ),);
}
#[test]
fn returns_skipped_when_project_lockfile_has_merge_conflict_markers() {
    let (dir, config, root_manifest) = setup_fresh_install_with_config(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        "",
        |config| config.shared_workspace_lockfile = false,
    );
    let project_root = dir.path().join("packages/project");
    fs::create_dir_all(&project_root).expect("create project");
    fs::write(project_root.join("package.json"), r#"{"name":"project","version":"1.0.0"}"#)
        .expect("write project manifest");
    fs::write(
        project_root.join(Lockfile::FILE_NAME),
        "<<<<<<< ours\nlockfileVersion: '9.0'\n=======\nlockfileVersion: '10.0'\n>>>>>>> theirs\n",
    )
    .expect("write project lockfile");
    let project_manifest =
        PackageManifest::from_path(project_root.join("package.json")).expect("read manifest");

    let decision = check_workspace(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &root_manifest), (project_root, &project_manifest)],
        &BTreeMap::default(),
    );

    assert!(matches!(decision, Decision::Skipped { reason } if reason.contains("conflict")));
}
/// An older pnpm's frozen install recorded a conflicted lockfile as validated.
#[test]
fn returns_skipped_when_the_validated_lockfile_has_merge_conflict_markers() {
    let decision = decision_on_validated_conflict_markers(|_| {});
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("conflict")),
        "{decision:?}",
    );
}
/// No install writes the merge while the lockfile is disabled, so markers an
/// install has already validated must not keep the fast path off.
#[test]
fn validated_conflict_markers_keep_the_fast_path_when_the_lockfile_is_disabled() {
    assert_eq!(
        decision_on_validated_conflict_markers(|config| config.lockfile = false),
        Decision::UpToDate,
    );
}
fn decision_on_validated_conflict_markers(configure: impl FnOnce(&mut Config)) -> Decision {
    let (dir, config, manifest) = setup_fresh_install_with_config(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        "",
        configure,
    );
    fs::write(
        dir.path().join(Lockfile::FILE_NAME),
        "<<<<<<< ours\nlockfileVersion: '9.0'\n=======\nlockfileVersion: '9.0'\n>>>>>>> theirs\n",
    )
    .expect("write conflicted lockfile");
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];
    record_test_workspace_state(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &project_manifests,
    );
    // An install records these from the merge it holds in memory.
    let mut state = load_workspace_state(dir.path()).expect("load workspace state").unwrap();
    let validation = state.validation.as_mut().expect("recorded validation");
    let digest = validation.lockfile.clone().expect("recorded lockfile digest");
    validation.local_dependencies.insert(digest, LocalDependencies::default());
    update_workspace_state(dir.path(), &state).expect("write workspace state");

    check(dir.path(), config, pnpm_config::NodeLinker::Isolated, &project_manifests)
}
#[test]
fn returns_skipped_when_lockfile_is_not_a_regular_file() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    let lockfile_path = dir.path().join(Lockfile::FILE_NAME);
    fs::remove_file(&lockfile_path).expect("remove lockfile");
    fs::create_dir(&lockfile_path).expect("replace lockfile with directory");

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );

    dbg!(&decision);
    assert!(matches!(
        decision,
        Decision::Skipped { reason } if reason.contains("cannot be checked")
    ));
}
#[cfg(unix)]
#[test]
fn returns_skipped_without_following_a_lockfile_symlink() {
    use std::os::unix::fs::symlink;

    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    let lockfile_path = dir.path().join(Lockfile::FILE_NAME);
    fs::remove_file(&lockfile_path).expect("remove lockfile");
    symlink("/dev/zero", &lockfile_path).expect("replace lockfile with symlink");

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );

    dbg!(&decision);
    assert!(matches!(
        decision,
        Decision::Skipped { reason } if reason.contains("cannot be checked")
    ));
}
/// A changed lockfile is scanned whole, however large: every one that
/// passes the scan is parsed in full next, so no size budget can save
/// anything. Here the file is a valid lockfile padded past 16 MiB with a
/// comment.
#[test]
fn scans_a_large_changed_lockfile_to_the_end() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    fs::write(dir.path().join(Lockfile::FILE_NAME), large_lockfile(None)).expect("write lockfile");
    let lockfile = Lockfile::load_wanted_from_dir(dir.path())
        .expect("parse the padded lockfile")
        .expect("padded lockfile on disk");

    let decision = check_with_lockfile(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
        &lockfile,
    );

    assert_eq!(decision, Decision::UpToDate);
}
const EMPTY_LOCKFILE_WITH_SETTINGS: &str = "lockfileVersion: '9.0'\nsettings:\n  addMissingPeerTypes: true\n  autoDedupe: true\n  autoInstallPeers: true\n  dedupeInjectedDeps: true\n  excludeLinksFromLockfile: false\n  linkWorkspacePackages: false\nimporters:\n  .: {}\n";

#[test]
fn marker_bytes_inside_a_line_are_no_merge_conflict() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    let content = format!("# <<<<<<< HEAD\n{EMPTY_LOCKFILE_WITH_SETTINGS}");
    fs::write(dir.path().join(Lockfile::FILE_NAME), content).expect("write lockfile");
    let lockfile = Lockfile::load_wanted_from_dir(dir.path())
        .expect("parse the lockfile")
        .expect("lockfile on disk");

    let decision = check_with_lockfile(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
        &lockfile,
    );

    assert_eq!(decision, Decision::UpToDate);
}
#[test]
fn finds_a_conflict_marker_deep_in_a_large_changed_lockfile() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    fs::write(dir.path().join(Lockfile::FILE_NAME), large_lockfile(Some("<<<<<<< HEAD\n")))
        .expect("write lockfile");

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );

    assert!(matches!(decision, Decision::Skipped { reason } if reason.contains("conflict")));
}
/// Rewrite the wanted lockfile so a content check would report the project
/// outdated, keeping its size and its mtime.
fn poison_lockfile_content(workspace_root: &std::path::Path) {
    let path = workspace_root.join(Lockfile::FILE_NAME);
    let modified = fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap();
    fs::write(&path, super::FOO_LOCKFILE.replace("1.0.0", "1.0.1")).unwrap();
    pnpm_testing_utils_registry::fs::set_mtime(&path, modified);
}

/// A lockfile edit that restores both its size and its mtime still moves the
/// change time (the inode's on Unix, NTFS's on Windows), which the recorded
/// signature compares.
#[test]
fn a_lockfile_edit_that_restores_its_size_and_mtime_is_detected() {
    let (dir, config) = setup_content_check_project();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];
    assert_eq!(content_check_decision(&dir, config, true, &project_manifests), Decision::UpToDate);

    poison_lockfile_content(dir.path());
    assert!(matches!(
        content_check_decision(&dir, config, true, &project_manifests),
        Decision::Skipped { .. }
    ));
}
/// An empty lockfile followed by 17 MiB of comment lines, then `tail`.
fn large_lockfile(tail: Option<&str>) -> String {
    const COMMENT_LINE: &str =
        "# padding padding padding padding padding padding padding padding\n";
    let mut lockfile = String::from(EMPTY_LOCKFILE_WITH_SETTINGS);
    let target = 17 * 1024 * 1024;
    lockfile.reserve(target + COMMENT_LINE.len());
    while lockfile.len() < target {
        lockfile.push_str(COMMENT_LINE);
    }
    lockfile.push_str(tail.unwrap_or_default());
    lockfile
}
#[test]
fn returns_skipped_when_current_lockfile_missing_for_non_empty_wanted_lockfile() {
    let (dir, config) = setup_content_check_project();
    fs::remove_file(config.install_state_dir.join(Lockfile::CURRENT_FILE_NAME)).unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("current lockfile")),
        "expected Skipped(current lockfile missing), got {decision:?}",
    );
}
#[test]
fn returns_skipped_when_current_lockfile_missing_for_wanted_lockfile_with_importer_deps() {
    let (dir, config) = setup_content_check_project();
    let workspace_root = dir.path();
    fs::write(workspace_root.join(Lockfile::FILE_NAME), FOO_LOCKFILE_WITHOUT_PACKAGES).unwrap();

    let settings =
        current_settings(config, pnpm_config::NodeLinker::Isolated, isolated_included(), None);
    let mut projects = BTreeMap::new();
    projects.insert(
        workspace_root.to_string_lossy().into_owned(),
        ProjectEntry {
            name: Some("root".into()),
            version: Some("1.0.0".into()),
            has_modules_dir: false,
        },
    );
    write_state(workspace_root, backdate_validated_files(workspace_root), settings, projects);

    fs::remove_file(config.install_state_dir.join(Lockfile::CURRENT_FILE_NAME)).unwrap();
    let manifest = PackageManifest::from_path(workspace_root.join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(workspace_root.to_path_buf(), &manifest)]);
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("current lockfile")),
        "expected Skipped(current lockfile missing), got {decision:?}",
    );
}
#[test]
fn returns_skipped_when_current_lockfile_is_empty_for_non_empty_wanted_lockfile() {
    let (dir, config) = setup_content_check_project();
    fs::write(config.install_state_dir.join(Lockfile::CURRENT_FILE_NAME), "").unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("current lockfile")),
        "expected Skipped(current lockfile missing), got {decision:?}",
    );
}
/// A manifest rewrite that leaves the dependency fields intact (the
/// shape `touch package.json` / `npm pkg set/delete` produce) must
/// still short-circuit because the wanted lockfile remains up to date.
#[test]
fn returns_up_to_date_when_touched_manifest_still_satisfies_lockfile() {
    let (dir, config) = setup_content_check_project();

    fs::write(dir.path().join("package.json"), FOO_MANIFEST).unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);
    assert_eq!(decision, Decision::UpToDate);
}
/// A wanted lockfile rewritten after the last install (newer than the
/// current lockfile, different content) cannot short-circuit: the
/// modules directory no longer reflects it, the
/// `RUN_CHECK_DEPS_OUTDATED_DEPS` outcome.
#[test]
fn returns_skipped_when_wanted_lockfile_diverged_from_current() {
    let (dir, config) = setup_content_check_project();

    fs::write(dir.path().join("package.json"), FOO_MANIFEST).unwrap();
    fs::write(dir.path().join(Lockfile::FILE_NAME), FOO_LOCKFILE.replace("1.0.0", "1.0.1"))
        .unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("not up to date")),
        "expected Skipped(outdated deps), got {decision:?}",
    );
}
/// A wanted lockfile rewritten after the last install may still describe
/// the tree on disk: a snapshot no importer reaches is never materialized,
/// and a top-level key pnpm does not define (an embedder's extension block,
/// as Bit records beside pnpm's keys) is never written to the current
/// lockfile. Neither difference makes the installed dependencies outdated.
#[test]
fn returns_up_to_date_when_the_newer_wanted_lockfile_differs_only_in_unmaterialized_content() {
    let (dir, config) = setup_content_check_project();

    fs::write(
        dir.path().join(Lockfile::FILE_NAME),
        FOO_LOCKFILE_WITH_UNREACHABLE_BAR_AND_EXTENSION,
    )
    .unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);
    assert_eq!(decision, Decision::UpToDate);
}

/// A state that verified the registry keys of the lockfile it recorded says
/// nothing about a lockfile rewritten since, even one that materializes the
/// same tree.
#[test]
fn returns_skipped_when_the_changed_lockfile_records_outdated_registry_keys() {
    let (dir, config, manifest) = setup_changed_lockfile_with_outdated_registry_keys();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("registry keys")),
        "expected Skipped(outdated registry keys), got {decision:?}",
    );
}

/// A script runs the same whatever keys the lockfile records, so the run
/// gate passes, but the state it records leaves the re-keying to the next
/// install.
#[test]
fn run_gate_passes_on_a_changed_lockfile_with_outdated_registry_keys() {
    let (dir, config, manifest) = setup_changed_lockfile_with_outdated_registry_keys();
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];

    assert_eq!(
        single_project_deps_status(&dir, config, &project_manifests),
        RunDepsStatus::UpToDate,
    );
    let state = load_workspace_state(dir.path())
        .expect("read the workspace state")
        .expect("a workspace state");
    assert_eq!(state.settings.registry_prefixes, None);
    assert!(matches!(
        content_check_decision(&dir, config, false, &project_manifests),
        Decision::Skipped { reason } if reason.contains("settings"),
    ));
}

/// A project installed from [`WORK_FOO_LOCKFILE`] with its registry keys
/// verified, whose lockfile then gained a `bar@1.0.0` entry no importer
/// reaches, keyed without the declared prefix.
fn setup_changed_lockfile_with_outdated_registry_keys()
-> (tempfile::TempDir, &'static Config, PackageManifest) {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    fs::write(workspace_root.join("package.json"), FOO_MANIFEST).unwrap();
    fs::write(workspace_root.join(Lockfile::FILE_NAME), WORK_FOO_LOCKFILE).unwrap();
    let manifest = PackageManifest::from_path(workspace_root.join("package.json")).unwrap();

    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    config.install_state_dir = workspace_root.join("node_modules/.pnpm");
    config.registries_by_prefix.insert("work".to_string(), config.registry.clone());
    fs::create_dir_all(&config.install_state_dir).unwrap();
    fs::write(config.install_state_dir.join(Lockfile::CURRENT_FILE_NAME), WORK_FOO_LOCKFILE)
        .unwrap();
    let config = config.leak();
    super::record_test_workspace_state(
        workspace_root,
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(workspace_root.to_path_buf(), &manifest)],
    );

    fs::write(
        workspace_root.join(Lockfile::FILE_NAME),
        format!("{WORK_FOO_LOCKFILE}\n  bar@1.0.0: {{}}\n").replacen(
            "packages:\n",
            "packages:\n\n  bar@1.0.0:\n    resolution: {integrity: sha512-bbb}\n",
            1,
        ),
    )
    .unwrap();
    (dir, config, manifest)
}

/// [`FOO_LOCKFILE`] keyed by a `work` prefix declared for the default
/// registry.
const WORK_FOO_LOCKFILE: &str = "lockfileVersion: '9.0'

settings:
  addMissingPeerTypes: true
  autoDedupe: true
  autoInstallPeers: true
  dedupeInjectedDeps: true
  excludeLinksFromLockfile: false
  linkWorkspacePackages: false

importers:

  .:
    dependencies:
      foo:
        specifier: ^1.0.0
        version: work:1.0.0

packages:

  foo@work:1.0.0:
    resolution: {integrity: sha512-aaa}

snapshots:

  foo@work:1.0.0: {}
";

/// [`FOO_LOCKFILE`] plus a `bar@1.0.0` no importer depends on and a `bit:`
/// block pnpm does not define; what it materializes is [`FOO_LOCKFILE`].
const FOO_LOCKFILE_WITH_UNREACHABLE_BAR_AND_EXTENSION: &str = "lockfileVersion: '9.0'

settings:
  addMissingPeerTypes: true
  autoDedupe: true
  autoInstallPeers: true
  dedupeInjectedDeps: true
  excludeLinksFromLockfile: false
  linkWorkspacePackages: false

importers:

  .:
    dependencies:
      foo:
        specifier: ^1.0.0
        version: 1.0.0

packages:

  bar@1.0.0:
    resolution: {integrity: sha512-bbb}

  foo@1.0.0:
    resolution: {integrity: sha512-aaa}

snapshots:

  bar@1.0.0: {}

  foo@1.0.0: {}

bit:
  depsRequiringBuild: []
";
/// Only the wanted lockfile changed (a `git checkout` / stash-restore of
/// just `pnpm-lock.yaml`), with every manifest left untouched. The
/// manifest-mtime fast path must not skip the lockfile change.
#[test]
fn returns_skipped_when_only_the_lockfile_changed() {
    let (dir, config) = setup_content_check_project();

    // Rewrite only the wanted lockfile; package.json keeps its original
    // (pre-state) mtime, so `modifiedProjects` is empty.
    fs::write(dir.path().join(Lockfile::FILE_NAME), FOO_LOCKFILE.replace("1.0.0", "1.0.1"))
        .unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("not up to date")),
        "expected Skipped(outdated deps), got {decision:?}",
    );
}
/// `pnpm-lock.yaml` deleted while `node_modules` (and its current
/// lockfile) is intact: the current lockfile stands in as the wanted
/// one, and the fast path regenerates `pnpm-lock.yaml` from it instead
/// of falling into the full install pipeline.
#[test]
fn regenerates_missing_wanted_lockfile_from_current_when_manifests_unchanged() {
    let (dir, config) = setup_content_check_project();
    fs::remove_file(dir.path().join(Lockfile::FILE_NAME)).unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);
    assert_eq!(decision, Decision::UpToDate);

    let regenerated = Lockfile::load_wanted_from_dir(dir.path())
        .expect("parse regenerated pnpm-lock.yaml")
        .expect("pnpm-lock.yaml must be regenerated from the current lockfile");
    let mut current =
        Lockfile::load_current_from_install_state_dir(&config.install_state_dir).unwrap().unwrap();
    assert_eq!(regenerated.lockfile_version, config.lockfile_format.version());
    current.lockfile_version = regenerated.lockfile_version;
    assert_eq!(regenerated, current);
}
/// Same as above with a touched (content-identical) manifest, the
/// content re-check runs against the current lockfile.
#[test]
fn regenerates_missing_wanted_lockfile_when_touched_manifest_satisfies_current() {
    let (dir, config) = setup_content_check_project();
    fs::remove_file(dir.path().join(Lockfile::FILE_NAME)).unwrap();
    fs::write(dir.path().join("package.json"), FOO_MANIFEST).unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);
    assert_eq!(decision, Decision::UpToDate);
    assert!(
        dir.path()
            .join(Lockfile::FILE_NAME)
            .exists(),
        "pnpm-lock.yaml must be regenerated",
    );
}
/// A manifest that no longer matches the current lockfile cannot ride
/// the current-as-wanted fallback, the full install must resolve.
#[test]
fn returns_skipped_when_missing_wanted_lockfile_and_manifest_adds_a_dependency() {
    let (dir, config) = setup_content_check_project();
    fs::remove_file(dir.path().join(Lockfile::FILE_NAME)).unwrap();
    fs::write(
        dir.path().join("package.json"),
        r#"{"name":"root","version":"1.0.0","dependencies":{"foo":"^1.0.0","bar":"^2.0.0"}}"#,
    )
    .unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("satisfied")),
        "expected Skipped(no longer satisfied), got {decision:?}",
    );
    assert!(
        !dir.path()
            .join(Lockfile::FILE_NAME)
            .exists(),
        "must not regenerate on a failed check",
    );
}
/// Workspace mode: deleted `pnpm-lock.yaml` + touched manifest takes
/// the current-as-wanted fallback, regenerates the lockfile, and
/// refreshes the state timestamp.
#[test]
fn workspace_regenerates_missing_wanted_lockfile_and_bumps_state() {
    let (dir, config) = setup_content_check_project();
    let before = pnpm_workspace_state::load_workspace_state(dir.path())
        .unwrap()
        .unwrap()
        .last_validated_timestamp;
    fs::remove_file(dir.path().join(Lockfile::FILE_NAME)).unwrap();
    fs::write(dir.path().join("package.json"), FOO_MANIFEST).unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision =
        content_check_decision(&dir, config, true, &[(dir.path().to_path_buf(), &manifest)]);
    assert_eq!(decision, Decision::UpToDate);
    assert!(
        dir.path()
            .join(Lockfile::FILE_NAME)
            .exists(),
        "pnpm-lock.yaml must be regenerated",
    );
    let after = pnpm_workspace_state::load_workspace_state(dir.path())
        .unwrap()
        .unwrap()
        .last_validated_timestamp;
    assert!(after > before, "expected the state timestamp to advance ({before} -> {after})");
}

#[test]
fn run_gate_refuses_a_missing_wanted_lockfile() {
    let (dir, config) = setup_content_check_project();
    fs::remove_file(dir.path().join(Lockfile::FILE_NAME)).unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let status = single_project_deps_status(&dir, config, &[(dir.path().to_path_buf(), &manifest)]);

    assert!(
        matches!(&status, RunDepsStatus::Outdated { issue, .. } if issue.contains("Cannot find")),
        "expected Outdated(no lockfile), got {status:?}",
    );
}

#[test]
fn lockfile_rewritten_after_the_drift_stat_is_not_unchanged() {
    let (dir, config) = setup_content_check_project();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];
    let check = OptimisticRepeatInstallCheck {
        workspace_root: dir.path(),
        config,
        project_manifests: crate::DeclaredManifests::new(&project_manifests),
        is_workspace_install: false,
        lockfile: MaybeLazyLockfile::Loaded(None),
        catalogs: &BTreeMap::default(),
        layout: crate::RepeatInstallLayout {
            node_linker: pnpm_config::NodeLinker::Isolated,
            included: isolated_included(),
            supported_architectures: None,
        },
        manifests: crate::RepeatInstallManifests::ON_DISK,
    };
    let state = load_workspace_state(dir.path()).unwrap().unwrap();
    let drift = InputDrift::compute(&check, &state);
    assert!(drift.lockfile_unchanged());

    let lockfile_path = dir.path().join(Lockfile::FILE_NAME);
    set_mtime_ms(&lockfile_path, recorded_timestamp(dir.path()) + MTIME_STEP_MS);
    assert!(!drift.lockfile_unchanged());
}

#[test]
fn single_project_run_check_converges_after_lockfile_content_matches() {
    let (dir, config) = setup_content_check_project();
    let before = recorded_timestamp(dir.path());
    date_lockfile_after(dir.path(), before);
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    assert_eq!(
        single_project_deps_status(&dir, config, &[(dir.path().to_path_buf(), &manifest)],),
        RunDepsStatus::UpToDate,
    );
    let refreshed = recorded_timestamp(dir.path());
    assert!(refreshed > before);

    let recorded = super::recorded_state_text(dir.path());
    assert_eq!(
        single_project_deps_status(&dir, config, &[(dir.path().to_path_buf(), &manifest)],),
        RunDepsStatus::UpToDate,
    );
    assert_eq!(
        super::recorded_state_text(dir.path()),
        recorded,
        "a converged check records nothing",
    );
}

#[test]
fn lockfile_mtime_after_keeps_off_an_exact_second() {
    let cases = [(1_700_000_000_123, 1_700_000_001_123), (1_699_999_999_000, 1_699_999_999_999)];
    for (recorded, mtime) in cases {
        assert_eq!(lockfile_mtime_after(recorded), mtime, "recorded={recorded}");
    }
}

#[test]
fn single_project_repeat_install_converges_after_lockfile_content_matches() {
    let (dir, config) = setup_content_check_project();
    let before = recorded_timestamp(dir.path());
    date_lockfile_after(dir.path(), before);
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];

    assert_eq!(content_check_decision(&dir, config, false, &project_manifests), Decision::UpToDate);
    let refreshed = recorded_timestamp(dir.path());
    assert!(refreshed > before);

    let recorded = super::recorded_state_text(dir.path());
    assert_eq!(content_check_decision(&dir, config, false, &project_manifests), Decision::UpToDate);
    assert_eq!(
        super::recorded_state_text(dir.path()),
        recorded,
        "a converged check records nothing",
    );
}
/// `lockfile: false` (pnpm's `useLockfile: false`) disables the
/// regeneration but keeps the fast path.
#[test]
fn does_not_regenerate_wanted_lockfile_when_lockfile_writing_disabled() {
    let (dir, config) = setup_content_check_project();
    // `Config` is leaked per test; build a second one with `lockfile`
    // off instead of mutating the shared reference.
    let mut no_lockfile_config = config.clone();
    no_lockfile_config.lockfile = false;
    let no_lockfile_config = no_lockfile_config.leak();
    fs::remove_file(dir.path().join(Lockfile::FILE_NAME)).unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let decision = content_check_decision(
        &dir,
        no_lockfile_config,
        false,
        &[(dir.path().to_path_buf(), &manifest)],
    );
    assert_eq!(decision, Decision::UpToDate);
    assert!(
        !dir.path()
            .join(Lockfile::FILE_NAME)
            .exists(),
        "lockfile: false must skip the write",
    );
}

#[test]
fn install_and_run_refuse_missing_branch_lockfile_even_when_current_lockfile_exists() {
    let (dir, config) = setup_content_check_project();
    let mut branch_config = config.clone();
    branch_config.use_git_branch_lockfile = true;
    let branch_config = branch_config.leak();
    fs::remove_file(dir.path().join(Lockfile::FILE_NAME)).unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];

    let decision = content_check_decision(&dir, branch_config, true, &project_manifests);
    assert_eq!(decision, Decision::Skipped { reason: "the branch lockfile is missing" });

    let status = super::workspace_deps_status(&dir, branch_config, &project_manifests);
    assert_eq!(
        status,
        RunDepsStatus::Outdated {
            issue: format!("Cannot find a lockfile in {}", dir.path().display()),
            install_args: Vec::new(),
            dependency_filters: Vec::new(),
        },
    );

    let mut no_lockfile_branch_config = branch_config.clone();
    no_lockfile_branch_config.lockfile = false;
    let no_lockfile_branch_config = no_lockfile_branch_config.leak();
    assert_eq!(
        content_check_decision(&dir, no_lockfile_branch_config, false, &project_manifests),
        Decision::UpToDate,
    );
    assert_eq!(
        super::workspace_deps_status(&dir, no_lockfile_branch_config, &project_manifests),
        RunDepsStatus::UpToDate,
    );
}
/// On a sub-second filesystem the lockfile freshness check uses
/// whole-millisecond precision so the unchanged lockfile is never flagged
/// against its own millisecond-truncated baseline (which the nanosecond
/// manifest comparison would), while an external edit a millisecond later
/// is still caught. On a whole-second-mtime filesystem the whole second is
/// possibly-after, so a same-second external edit falls through to the
/// content check.
#[test]
fn lockfile_check_does_not_self_flag_its_own_baseline() {
    let ms = 1_700_000_000_000_i64;
    let subsecond_ns = ms * 1_000_000 + 500_000; // .5 ms into its millisecond
    let fine = FileMtime { ms, ns: subsecond_ns, whole_second: false };

    // A manifest with this mtime would (correctly) be flagged via
    // nanoseconds against a baseline equal to its own truncated ms:
    assert!(modified_at_or_after(fine, ms));
    // The lockfile must NOT self-flag against that same baseline:
    assert!(!lockfile_modified_since(fine, ms));
    // An external edit a whole millisecond later is still caught:
    assert!(lockfile_modified_since(
        FileMtime { ms: ms + 1, ns: subsecond_ns, whole_second: false },
        ms
    ));

    // Whole-second (coarse) filesystem: the whole second is possibly-after
    // its own baseline, so a same-second external edit is not missed.
    let coarse = FileMtime { ms, ns: ms * 1_000_000, whole_second: true };
    assert!(lockfile_modified_since(coarse, ms));
    // A whole second entirely before the baseline is not flagged.
    assert!(!lockfile_modified_since(coarse, ms + 1_000));
}
/// The mtime the install's own lockfile write lands on in the tests
/// below. Deliberately not a whole second: a whole-second lockfile mtime
/// counts its entire second as possibly-modified, which would route every
/// project into the content check and mask what these tests assert.
const COMMITTING_LOCKFILE_MS: i64 = 1_700_000_000_123;

/// An install records `lastValidatedTimestamp` once it has committed
/// everything, which is later than the lockfile it wrote and later still
/// than the manifests it read. A dependency edit that lands in that gap is
/// absent from the lockfile, so the single-project fast path has to see it
/// ([#14890](https://github.com/pnpm/pnpm/issues/14890)).
fn setup_edit_during_install() -> (tempfile::TempDir, &'static Config, PackageManifest) {
    let (dir, config) = setup_content_check_project();
    fs::write(
        dir.path().join("package.json"),
        r#"{"name":"root","version":"1.0.0","dependencies":{"foo":"^1.0.0","bar":"^2.0.0"}}"#,
    )
    .unwrap();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();
    set_mtime_ms(&dir.path().join(Lockfile::FILE_NAME), COMMITTING_LOCKFILE_MS);
    set_mtime_ms(
        &config.install_state_dir.join(Lockfile::CURRENT_FILE_NAME),
        COMMITTING_LOCKFILE_MS,
    );
    set_mtime_ms(&dir.path().join("package.json"), COMMITTING_LOCKFILE_MS + 250);

    let mut state = load_workspace_state(dir.path()).unwrap().unwrap();
    state.last_validated_timestamp = COMMITTING_LOCKFILE_MS + 500;
    update_workspace_state(dir.path(), &state).unwrap();

    (dir, config, manifest)
}
#[test]
fn install_detects_a_manifest_edit_that_landed_while_the_install_was_committing() {
    let (dir, config, manifest) = setup_edit_during_install();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);

    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("satisfied")),
        "expected Skipped(no longer satisfied), got {decision:?}",
    );
}
/// `verifyDepsBeforeRun` must reach the same verdict the install fast path
/// does, or `pnpm run` executes scripts against a `node_modules` that no
/// longer matches the manifest.
#[test]
fn run_gate_detects_a_manifest_edit_that_landed_while_the_install_was_committing() {
    let (dir, config, manifest) = setup_edit_during_install();
    let state = load_workspace_state(dir.path()).unwrap().unwrap();

    let status = check_deps_status_before_run(
        &OptimisticRepeatInstallCheck {
            workspace_root: dir.path(),
            config,
            project_manifests: crate::DeclaredManifests::new(&[(
                dir.path().to_path_buf(),
                &manifest,
            )]),
            is_workspace_install: false,
            lockfile: MaybeLazyLockfile::Loaded(None),
            catalogs: &BTreeMap::default(),
            layout: crate::RepeatInstallLayout {
                node_linker: pnpm_config::NodeLinker::Isolated,
                included: isolated_included(),
                supported_architectures: None,
            },
            manifests: crate::RepeatInstallManifests::ON_DISK,
        },
        &state,
        &[],
    );

    assert!(
        matches!(&status, RunDepsStatus::Outdated { issue, .. } if issue.contains("satisfied")),
        "expected Outdated(no longer satisfied), got {status:?}",
    );
}

#[test]
fn lockfile_refresh_does_not_hide_a_manifest_edit_during_commit() {
    let (dir, config) = setup_content_check_project();
    let before = recorded_timestamp(dir.path());
    let lockfile_path = dir.path().join(Lockfile::FILE_NAME);
    set_mtime_ms(&lockfile_path, before + MTIME_STEP_MS);
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();
    assert_eq!(
        single_project_deps_status(&dir, config, &[(dir.path().to_path_buf(), &manifest)],),
        RunDepsStatus::UpToDate,
    );

    let refreshed = recorded_timestamp(dir.path());
    let lockfile_mtime = refreshed - 2 * MTIME_STEP_MS;
    set_mtime_ms(&lockfile_path, lockfile_mtime);
    set_mtime_ms(&config.install_state_dir.join(Lockfile::CURRENT_FILE_NAME), lockfile_mtime);
    fs::write(
        dir.path().join("package.json"),
        r#"{"name":"root","version":"1.0.0","dependencies":{"foo":"^1.0.0","bar":"^2.0.0"}}"#,
    )
    .unwrap();
    set_mtime_ms(&dir.path().join("package.json"), refreshed - MTIME_STEP_MS);
    let edited = PackageManifest::from_path(dir.path().join("package.json")).unwrap();

    let status = single_project_deps_status(&dir, config, &[(dir.path().to_path_buf(), &edited)]);
    assert!(
        matches!(&status, RunDepsStatus::Outdated { issue, .. } if issue.contains("satisfied")),
        "expected Outdated(no longer satisfied), got {status:?}",
    );
}
/// Measuring against the lockfile only widens the window a manifest edit
/// is caught in. An untouched manifest older than the lockfile still takes
/// the pure-mtime fast path.
#[test]
fn keeps_the_fast_path_for_a_manifest_older_than_the_lockfile() {
    let (dir, config) = setup_content_check_project();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();
    set_mtime_ms(&dir.path().join("package.json"), COMMITTING_LOCKFILE_MS);
    set_mtime_ms(&dir.path().join(Lockfile::FILE_NAME), COMMITTING_LOCKFILE_MS + 250);
    set_mtime_ms(
        &config.install_state_dir.join(Lockfile::CURRENT_FILE_NAME),
        COMMITTING_LOCKFILE_MS + 250,
    );

    let mut state = load_workspace_state(dir.path()).unwrap().unwrap();
    state.last_validated_timestamp = COMMITTING_LOCKFILE_MS + 500;
    update_workspace_state(dir.path(), &state).unwrap();

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );

    assert_eq!(decision, Decision::UpToDate);
}
#[test]
fn detects_an_edit_during_install_against_the_current_lockfile_stand_in() {
    let (dir, config, manifest) = setup_edit_during_install();
    fs::remove_file(dir.path().join(Lockfile::FILE_NAME)).unwrap();

    let decision =
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &manifest)]);

    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("satisfied")),
        "expected Skipped(no longer satisfied), got {decision:?}",
    );
}

/// A workspace without projects has no manifest to compare, but a changed
/// lockfile still has to parse before the fast path may skip the install.
#[test]
fn workspace_without_projects_refuses_a_changed_unparsable_lockfile() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let lockfile_path = workspace_root.join(Lockfile::FILE_NAME);
    fs::write(&lockfile_path, "lockfileVersion: '9.0'\n").unwrap();
    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    fs::create_dir_all(&config.modules_dir).unwrap();
    let config = config.leak();
    let settings =
        current_settings(config, pnpm_config::NodeLinker::Isolated, isolated_included(), None);
    let timestamp = backdate_validated_files(workspace_root);
    write_state(workspace_root, timestamp, settings, BTreeMap::new());
    fs::write(&lockfile_path, "lockfileVersion: '9.0'\nimporters: [\n").unwrap();
    set_mtime_ms(&lockfile_path, timestamp + MTIME_STEP_MS);

    let lazy =
        LazyLockfile::deferred(workspace_root.to_path_buf(), config.wanted_lockfile_selection());
    let decision = check_optimistic_repeat_install(&OptimisticRepeatInstallCheck {
        workspace_root,
        config,
        project_manifests: crate::DeclaredManifests::new(&[]),
        is_workspace_install: true,
        lockfile: MaybeLazyLockfile::Lazy(&lazy),
        catalogs: &BTreeMap::default(),
        layout: crate::RepeatInstallLayout {
            node_linker: pnpm_config::NodeLinker::Isolated,
            included: isolated_included(),
            supported_architectures: None,
        },
        manifests: crate::RepeatInstallManifests::ON_DISK,
    });
    assert_eq!(
        decision,
        Decision::Skipped { reason: "the wanted lockfile cannot be read or parsed" },
    );
}

/// A lockfile stat'd in the clock tick its validation was recorded in could
/// have changed again unseen, so the next check reads it. That check records
/// the stat again, after which it stands for the content.
#[test]
fn a_lockfile_recorded_in_the_same_tick_is_read_once_more() {
    let (dir, config) = setup_content_check_project();
    let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];
    let mut state = load_workspace_state(dir.path()).unwrap().unwrap();
    let validation = state.validation.as_mut().expect("a recorded validation");
    let lockfile_key = dir
        .path()
        .join(Lockfile::FILE_NAME)
        .to_string_lossy()
        .into_owned();
    let signature = &validation.files[&lockfile_key];
    validation.recorded_at_ns =
        signature.ctime_ns.unwrap_or(signature.mtime_ns).max(signature.mtime_ns);
    update_workspace_state(dir.path(), &state).unwrap();
    super::wait_for_the_next_filesystem_tick(dir.path());

    assert_eq!(content_check_decision(&dir, config, true, &project_manifests), Decision::UpToDate);
    let recorded = super::recorded_state_text(dir.path());
    assert_ne!(
        recorded,
        format!("{}\n", serde_json::to_string_pretty(&state).unwrap()),
        "the check records the lockfile's stat again",
    );
    assert_eq!(content_check_decision(&dir, config, true, &project_manifests), Decision::UpToDate);
    assert_eq!(
        super::recorded_state_text(dir.path()),
        recorded,
        "a converged check records nothing",
    );
}
