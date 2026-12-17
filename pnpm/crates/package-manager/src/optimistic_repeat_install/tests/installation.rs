use super::{
    super::{
        Decision,
        OptimisticRepeatInstallCheck,
        check_optimistic_repeat_install,
        deps_status::install_args_from_state,
    },
    assert_deps_status_converges_after_collision,
    backdate_validated_files,
    check,
    check_with_lockfile,
    content_check_decision,
    isolated_included,
    setup_content_check_project,
    setup_fresh_install,
    setup_fresh_install_with_config,
    validate_existing_files,
    write_empty_lockfile,
    write_registry_lockfile,
    write_state,
};
use crate::install_state::{
    settings::current_settings,
    timestamps::{
        FileMtime,
        modified_at_or_after,
    },
};
use indexmap::IndexMap;
use pnpm_config::Config;
use pnpm_lockfile::MaybeLazyLockfile;
use pnpm_modules_yaml::IncludedDependencies;
use pnpm_package_manifest::PackageManifest;
use pnpm_workspace_state::{
    ProjectEntry,
    WorkspaceState,
    WorkspaceStateSettings,
};
use std::{
    collections::BTreeMap,
    fs,
};
use tempfile::tempdir;

/// Happy path: state is fresh, manifest hasn't been touched since
/// the validation, modules dir exists, `pnpm-lock.yaml` exists.
/// The fast path fires.
#[test]
fn returns_up_to_date_when_state_and_manifests_agree() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );
    assert_eq!(decision, Decision::UpToDate);
}
#[test]
fn returns_skipped_when_a_file_tarball_spec_points_to_a_directory() {
    let (dir, config, manifest) = setup_fresh_install(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        r#""dependencies":{"tar":"file:./vendor/tar.tgz"}"#,
    );
    fs::create_dir_all(dir.path().join("vendor/tar.tgz")).expect("create tarball-shaped dir");
    validate_existing_files(dir.path());

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );

    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("local file dependency")),
    );
}
#[test]
fn returns_up_to_date_when_bare_tarball_specs_are_ambiguous() {
    for spec in ["dependency.tgz", "user/repo.tgz"] {
        let (dir, config, manifest) = setup_fresh_install(
            pnpm_config::NodeLinker::Isolated,
            "root",
            "1.0.0",
            &format!(r#""dependencies":{{"tar":"{spec}"}}"#),
        );
        let path = dir.path().join(spec);
        fs::create_dir_all(path.parent().expect("tarball parent")).expect("create parent");
        fs::write(path, b"local file with an ambiguous specifier").expect("write local file");
        let lockfile = write_registry_lockfile(dir.path(), &config.install_state_dir, spec);
        validate_existing_files(dir.path());

        let decision = check_with_lockfile(
            dir.path(),
            config,
            pnpm_config::NodeLinker::Isolated,
            &[(dir.path().to_path_buf(), &manifest)],
            &lockfile,
        );
        assert_eq!(decision, Decision::UpToDate, "specifier {spec:?}");
    }
}
/// A local file dependency in a group excluded from the install must
/// not bail: the group isn't materialized, so its contents can't be
/// stale. A change to the include flags themselves is caught by the
/// settings comparison instead.
#[test]
fn returns_up_to_date_when_the_local_file_dependency_is_in_an_excluded_group() {
    let (dir, config, manifest) = setup_fresh_install(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        r#""optionalDependencies":{"foo":"file:../foo"}"#,
    );

    let included = IncludedDependencies {
        dependencies: true,
        dev_dependencies: true,
        optional_dependencies: false,
    };
    // Re-stamp the state with the same include flags the check runs
    // under, so the settings comparison passes and the include gate is
    // what gets exercised.
    let settings = current_settings(config, pnpm_config::NodeLinker::Isolated, included, None);
    let mut projects = BTreeMap::new();
    projects.insert(
        dir.path()
            .to_string_lossy()
            .into_owned(),
        ProjectEntry {
            name: Some("root".into()),
            version: Some("1.0.0".into()),
            has_modules_dir: false,
        },
    );
    write_state(dir.path(), backdate_validated_files(dir.path()), settings, projects);

    let decision = check_optimistic_repeat_install(&OptimisticRepeatInstallCheck {
        workspace_root: dir.path(),
        config,
        project_manifests: crate::DeclaredManifests::new(&[(dir.path().to_path_buf(), &manifest)]),
        is_workspace_install: false,
        lockfile: MaybeLazyLockfile::Loaded(None),
        catalogs: &BTreeMap::default(),
        layout: crate::RepeatInstallLayout {
            node_linker: pnpm_config::NodeLinker::Isolated,
            included,
            supported_architectures: None,
        },
        manifests: crate::RepeatInstallManifests::ON_DISK,
    });
    assert_eq!(decision, Decision::UpToDate);
}
/// The include gate is per-group: a local file dependency in a group
/// that *is* installed still bails even when other groups are excluded.
#[test]
fn returns_skipped_when_the_local_file_dependency_is_in_an_included_group() {
    let (dir, config, manifest) = setup_fresh_install(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        r#""dependencies":{"foo":"file:../foo"}"#,
    );

    let included = IncludedDependencies {
        dependencies: true,
        dev_dependencies: false,
        optional_dependencies: false,
    };
    let settings = current_settings(config, pnpm_config::NodeLinker::Isolated, included, None);
    let mut projects = BTreeMap::new();
    projects.insert(
        dir.path()
            .to_string_lossy()
            .into_owned(),
        ProjectEntry {
            name: Some("root".into()),
            version: Some("1.0.0".into()),
            has_modules_dir: false,
        },
    );
    write_state(dir.path(), backdate_validated_files(dir.path()), settings, projects);

    let decision = check_optimistic_repeat_install(&OptimisticRepeatInstallCheck {
        workspace_root: dir.path(),
        config,
        project_manifests: crate::DeclaredManifests::new(&[(dir.path().to_path_buf(), &manifest)]),
        is_workspace_install: false,
        lockfile: MaybeLazyLockfile::Loaded(None),
        catalogs: &BTreeMap::default(),
        layout: crate::RepeatInstallLayout {
            node_linker: pnpm_config::NodeLinker::Isolated,
            included,
            supported_architectures: None,
        },
        manifests: crate::RepeatInstallManifests::ON_DISK,
    });
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("local file dependency")),
    );
}
/// A `packageExtensions` entry injecting a local file dependency must
/// bail: extensions are merged into matching packages' manifests during
/// the full install, so the spec never appears in a project manifest.
#[test]
fn returns_skipped_when_a_package_extension_injects_a_local_file_dependency() {
    let (dir, config, manifest) = setup_fresh_install_with_config(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        r#""dependencies":{"foo":"^1.0.0"}"#,
        |config| {
            config.package_extensions = Some(IndexMap::from([(
                "foo@1".to_string(),
                pnpm_config::PackageExtension {
                    dependencies: Some(BTreeMap::from([(
                        "bar".to_string(),
                        "file:../bar".to_string(),
                    )])),
                    ..Default::default()
                },
            )]));
        },
    );

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("package extension")),
        "decision was {decision:?}",
    );
}
/// A local file dependency injected via a packageExtension's
/// optionalDependencies does not bail when optionals are excluded from
/// the install; they aren't installed, so their contents can't be stale.
#[test]
fn returns_up_to_date_when_a_package_extension_optional_dependency_is_excluded() {
    let (dir, config, manifest) = setup_fresh_install_with_config(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        r#""dependencies":{"foo":"^1.0.0"}"#,
        |config| {
            config.package_extensions = Some(IndexMap::from([(
                "foo@1".to_string(),
                pnpm_config::PackageExtension {
                    optional_dependencies: Some(BTreeMap::from([(
                        "bar".to_string(),
                        "file:../bar".to_string(),
                    )])),
                    ..Default::default()
                },
            )]));
        },
    );

    let included = IncludedDependencies {
        dependencies: true,
        dev_dependencies: true,
        optional_dependencies: false,
    };
    let settings = current_settings(config, pnpm_config::NodeLinker::Isolated, included, None);
    let mut projects = BTreeMap::new();
    projects.insert(
        dir.path()
            .to_string_lossy()
            .into_owned(),
        ProjectEntry {
            name: Some("root".into()),
            version: Some("1.0.0".into()),
            has_modules_dir: false,
        },
    );
    write_state(dir.path(), backdate_validated_files(dir.path()), settings, projects);

    let decision = check_optimistic_repeat_install(&OptimisticRepeatInstallCheck {
        workspace_root: dir.path(),
        config,
        project_manifests: crate::DeclaredManifests::new(&[(dir.path().to_path_buf(), &manifest)]),
        is_workspace_install: false,
        lockfile: MaybeLazyLockfile::Loaded(None),
        catalogs: &BTreeMap::default(),
        layout: crate::RepeatInstallLayout {
            node_linker: pnpm_config::NodeLinker::Isolated,
            included,
            supported_architectures: None,
        },
        manifests: crate::RepeatInstallManifests::ON_DISK,
    });
    assert_eq!(decision, Decision::UpToDate);
}
/// Specs the git, remote-tarball, and registry resolvers claim must not
/// bail, matching them would disable the fast path for every project
/// with git dependencies.
#[test]
fn returns_up_to_date_when_specs_are_not_local_paths() {
    let (dir, config, manifest) = setup_fresh_install(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        concat!(
            r#""dependencies":{"foo":"user/repo","bar":"github:user/repo","#,
            // `quux` is a git shorthand whose committish ends in .tgz; it
            // must not be mistaken for a local tarball.
            r#""baz":"https://example.com/pkg.tgz","qux":"~1.2.3","quux":"user/repo#release.tgz"}"#,
        ),
    );

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );
    assert_eq!(decision, Decision::UpToDate);
}
/// `optimistic_repeat_install: false` opts the user out entirely.
#[test]
fn returns_skipped_when_config_disabled() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let manifest_path = workspace_root.join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    let manifest = PackageManifest::from_path(manifest_path).unwrap();

    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    config.optimistic_repeat_install = false;
    let config = config.leak();

    // Even though the state file is missing (would also skip), the
    // disabled-config branch is checked first; that's the reason
    // string we assert on.
    let decision = check(
        workspace_root,
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(workspace_root.to_path_buf(), &manifest)],
    );
    assert!(matches!(decision, Decision::Skipped { reason } if reason.contains("disabled")));
}
/// No `.pnpm-workspace-state-v1.json` on disk → cannot prove
/// freshness.
#[test]
fn returns_skipped_when_no_state_file() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let manifest_path = workspace_root.join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    let manifest = PackageManifest::from_path(manifest_path).unwrap();

    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    let config = config.leak();

    let decision = check(
        workspace_root,
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(workspace_root.to_path_buf(), &manifest)],
    );
    assert!(
        matches!(decision, Decision::Skipped { reason } if reason.contains("no workspace state")),
    );
}
/// A manifest edited after the validation → must NOT short-circuit; the
/// regular install path needs to run.
#[test]
fn returns_skipped_when_the_manifest_changed_since_validation() {
    let (dir, config, _manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");

    let manifest_path = dir.path().join("package.json");
    fs::write(
        &manifest_path,
        r#"{"name":"root","version":"1.0.0","dependencies":{"foo":"1.0.0"}}"#,
    )
    .unwrap();
    let edited_manifest = PackageManifest::from_path(manifest_path).unwrap();

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &edited_manifest)],
    );
    assert!(matches!(decision, Decision::Skipped { .. }), "{decision:?}");
}
/// A manifest rewritten with the content it was validated with, as `touch`
/// or a formatter that changed nothing leaves it, keeps the fast path.
#[test]
fn returns_up_to_date_when_the_manifest_is_rewritten_unchanged() {
    let (dir, config, _manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");

    let manifest_path = dir.path().join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    pnpm_testing_utils_registry::fs::bump_mtime(&manifest_path);
    let rewritten_manifest = PackageManifest::from_path(manifest_path).unwrap();

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &rewritten_manifest)],
    );
    assert_eq!(decision, Decision::UpToDate);
}
/// The content check runs on a current-thread runtime, which cannot run the
/// manifest hooks, when no directory package needs them.
#[test]
fn returns_up_to_date_for_a_satisfied_edit_on_a_current_thread_runtime() {
    let (dir, config) = setup_content_check_project();
    let manifest_path = dir.path().join("package.json");
    fs::write(&manifest_path, super::FOO_MANIFEST_EDITED).unwrap();
    pnpm_testing_utils_registry::fs::bump_mtime(&manifest_path);
    let edited_manifest = PackageManifest::from_path(manifest_path).unwrap();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let decision = runtime.block_on(async {
        content_check_decision(&dir, config, false, &[(dir.path().to_path_buf(), &edited_manifest)])
    });
    assert_eq!(decision, Decision::UpToDate);
}
/// Drift in `minimumReleaseAge` invalidates the cached state. pnpm
/// resolves it to a concrete `1440` default and records it verbatim
/// (the raw value, not the `Some(0)`-disabled resolution), so pacquet
/// records and compares the raw value too.
#[test]
fn returns_skipped_when_minimum_release_age_drifts() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let manifest_path = workspace_root.join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    let manifest = PackageManifest::from_path(manifest_path).unwrap();

    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    fs::create_dir_all(&config.modules_dir).unwrap();
    config.minimum_release_age = Some(2880);
    let config = config.leak();

    let mut stale_config = Config::new();
    stale_config.modules_dir = config.modules_dir.clone();
    stale_config.minimum_release_age = Some(1440);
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
/// A state written before a registry prefix was declared, or by a pnpm that
/// did not key lockfile entries by it, proves nothing about the lockfile's
/// keys, so the install resolves and re-keys them.
#[test]
fn returns_skipped_when_the_declared_registry_prefixes_drift() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let manifest_path = workspace_root.join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    let manifest = PackageManifest::from_path(manifest_path).unwrap();

    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    fs::create_dir_all(&config.modules_dir).unwrap();
    config.registries_by_prefix.insert("work".to_string(), "https://npm.example.test/".to_string());
    let config = config.leak();

    let mut stale_config = Config::new();
    stale_config.modules_dir = config.modules_dir.clone();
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
/// A script runs the same whatever keys the lockfile records, so the run
/// gate leaves re-keying to the next install, which the state still asks
/// for.
#[test]
fn run_gate_passes_on_unverified_registry_prefixes() {
    let (dir, recorded_config, manifest) = setup_fresh_install_with_config(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        "",
        |_| {},
    );
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];
    let mut declared = recorded_config.clone();
    declared.registries_by_prefix.insert("work".to_string(), declared.registry.clone());
    let declared = declared.leak();

    let status = super::single_project_deps_status(&dir, declared, &project_manifests);

    assert_eq!(status, super::RunDepsStatus::UpToDate);
    let state = pnpm_workspace_state::load_workspace_state(dir.path())
        .expect("read the workspace state")
        .expect("a workspace state");
    assert_eq!(state.settings.registry_prefixes, None);
    assert!(matches!(
        check(dir.path(), declared, pnpm_config::NodeLinker::Isolated, &project_manifests),
        Decision::Skipped { reason } if reason.contains("settings"),
    ));
}
#[test]
fn both_gates_agree_through_decide_apart_from_the_policy_table() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];

    assert_eq!(
        check(dir.path(), config, pnpm_config::NodeLinker::Isolated, &project_manifests),
        Decision::UpToDate,
    );
    assert_eq!(
        super::single_project_deps_status(&dir, config, &project_manifests),
        super::RunDepsStatus::UpToDate,
    );

    let mut drifted = config.clone();
    drifted.virtual_store_dir_max_length += 1;
    let drifted = drifted.leak();

    assert!(matches!(
        check(dir.path(), drifted, pnpm_config::NodeLinker::Isolated, &project_manifests),
        Decision::Skipped { reason } if reason.contains("settings"),
    ));
    assert_eq!(
        super::single_project_deps_status(&dir, drifted, &project_manifests),
        super::RunDepsStatus::UpToDate,
    );
}
/// A scope routed to another registry leaves the lockfile's plain keys from
/// the old one, so the state recorded under the old routing calls for the
/// install that resolves them again, whether or not the registry declares a
/// prefix.
#[test]
fn returns_skipped_when_a_scope_moves_to_another_registry() {
    let work = "https://npm.work.test/";
    let (dir, recorded_config, manifest) = setup_fresh_install_with_config(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        "",
        |config| {
            config.registries_by_prefix.insert("work".to_string(), work.to_string());
        },
    );
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];
    let recorded = crate::install_state::settings::recorded_registry_prefixes(recorded_config);
    assert_eq!(recorded, Some(BTreeMap::from([("work".to_string(), work.to_string())])));

    let mut routed = recorded_config.clone();
    routed.registries_by_scope.insert("@corp".to_string(), work.to_string());
    let routed = routed.leak();

    assert_eq!(crate::install_state::settings::recorded_registry_prefixes(routed), recorded);
    assert_eq!(
        crate::install_state::settings::recorded_registry_routes(routed).get("@corp"),
        Some(&work.to_string()),
    );
    assert!(matches!(
        check(dir.path(), routed, pnpm_config::NodeLinker::Isolated, &project_manifests),
        Decision::Skipped { reason } if reason.contains("settings"),
    ));
}
/// A script runs the same whichever registry a scope routes to, so the run
/// gate leaves resolving against the new one to the next install, which the
/// state still asks for.
#[test]
fn run_gate_passes_when_a_scope_route_changes() {
    #[derive(Clone, Copy)]
    enum Scope {
        Routed,
        Unrouted,
    }
    struct Case {
        name: &'static str,
        resolved: Scope,
        installed: Option<Scope>,
        live: Scope,
    }
    for Case { name, resolved, installed, live } in [
        Case {
            name: "the route was removed",
            resolved: Scope::Routed,
            installed: None,
            live: Scope::Unrouted,
        },
        Case {
            name: "the route was added",
            resolved: Scope::Unrouted,
            installed: None,
            live: Scope::Routed,
        },
        Case {
            name: "the projects were installed under another route",
            resolved: Scope::Unrouted,
            installed: Some(Scope::Routed),
            live: Scope::Unrouted,
        },
    ] {
        eprintln!("case: {name}");
        let (dir, config) = super::setup_content_check_project();
        let mut routed = config.clone();
        routed.registries_by_scope.insert("@example".into(), "https://registry.example/".into());
        let routed: &'static Config = routed.leak();
        let config_of = |scope: Scope| match scope {
            Scope::Routed => routed,
            Scope::Unrouted => config,
        };
        let routes_of = |scope: Scope| {
            crate::install_state::settings::recorded_registry_routes(config_of(scope))
        };
        let mut state = pnpm_workspace_state::load_workspace_state(dir.path()).unwrap().unwrap();
        state.settings.registry_routes = Some(routes_of(resolved));
        state.settings.installed_registry_routes = installed.map(&routes_of);
        state.settings.selected_registry_routes_resolved = installed.is_some();
        pnpm_workspace_state::update_workspace_state(dir.path(), &state).unwrap();
        let live = config_of(live);
        // A script edit makes the passing gate record the state again.
        fs::write(dir.path().join("package.json"), super::FOO_MANIFEST_EDITED).unwrap();
        let manifest = PackageManifest::from_path(dir.path().join("package.json")).unwrap();
        let projects = [(dir.path().to_path_buf(), &manifest)];

        let status = super::single_project_deps_status(&dir, live, &projects);

        assert_eq!(status, super::RunDepsStatus::UpToDate);
        let state = pnpm_workspace_state::load_workspace_state(dir.path()).unwrap().unwrap();
        assert_eq!(state.settings.registry_routes, Some(routes_of(resolved)));
        assert_eq!(state.settings.installed_registry_routes, installed.map(&routes_of));
        assert_eq!(state.settings.selected_registry_routes_resolved, installed.is_some());
        assert!(matches!(
            check(dir.path(), live, pnpm_config::NodeLinker::Isolated, &projects),
            Decision::Skipped { reason } if reason.contains("settings"),
        ));
    }
}

/// Drift in `minimumReleaseAgeIgnoreMissingTime` invalidates the cached
/// state. pnpm resolves it to a concrete `true` default and records it,
/// so pacquet records and compares it too.
#[test]
fn returns_skipped_when_minimum_release_age_ignore_missing_time_drifts() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let manifest_path = workspace_root.join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    let manifest = PackageManifest::from_path(manifest_path).unwrap();

    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    fs::create_dir_all(&config.modules_dir).unwrap();
    config.minimum_release_age_ignore_missing_time = false;
    let config = config.leak();

    let mut stale_config = Config::new();
    stale_config.modules_dir = config.modules_dir.clone();
    stale_config.minimum_release_age_ignore_missing_time = true;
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
/// Drift in `ignoredOptionalDependencies` invalidates the cached
/// state.
#[test]
fn returns_skipped_when_ignored_optional_dependencies_drift() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let manifest_path = workspace_root.join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    let manifest = PackageManifest::from_path(manifest_path).unwrap();

    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    fs::create_dir_all(&config.modules_dir).unwrap();
    config.ignored_optional_dependencies = Some(vec!["new-pattern".to_string()]);
    let config = config.leak();

    let mut stale_config = Config::new();
    stale_config.modules_dir = config.modules_dir.clone();
    stale_config.ignored_optional_dependencies = Some(vec!["old-pattern".to_string()]);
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

/// Drift in `configDependencies` must defeat the install fast path as well as
/// the pre-run gate: `configDependencies` lives in the workspace manifest and
/// in a separate YAML document when merged into `pnpm-lock.yaml`, so neither
/// the manifest digest nor the main lockfile digest sees a removed entry.
#[test]
fn install_and_run_refuse_drifted_config_dependencies() {
    let (dir, recorded_config, manifest) = setup_fresh_install_with_config(
        pnpm_config::NodeLinker::Isolated,
        "root",
        "1.0.0",
        "",
        |config| {
            config.config_dependencies = Some(BTreeMap::from([(
                "my-cfg".into(),
                pnpm_workspace_state::ConfigDependency::VersionWithIntegrity(
                    "1.0.0+sha512-aaa".into(),
                ),
            )]));
        },
    );
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];
    assert_eq!(
        check(dir.path(), recorded_config, pnpm_config::NodeLinker::Isolated, &project_manifests),
        Decision::UpToDate,
    );

    let mut without_config_deps = recorded_config.clone();
    without_config_deps.config_dependencies = None;
    let without_config_deps = without_config_deps.leak();

    let decision = check(
        dir.path(),
        without_config_deps,
        pnpm_config::NodeLinker::Isolated,
        &project_manifests,
    );
    assert_eq!(decision, Decision::Skipped { reason: "config dependencies drift" });

    let status = super::single_project_deps_status(&dir, without_config_deps, &project_manifests);
    assert_eq!(
        status,
        super::RunDepsStatus::Outdated {
            issue: "Configuration dependencies are not up to date".to_string(),
            install_args: Vec::new(),
            dependency_filters: Vec::new(),
        },
    );
}
/// Drift in `packageExtensions` invalidates the cached state.
#[test]
fn returns_skipped_when_package_extensions_drift() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let manifest_path = workspace_root.join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    let manifest = PackageManifest::from_path(manifest_path).unwrap();

    let mut deps = std::collections::BTreeMap::new();
    deps.insert("dep-a".to_string(), "1.0.0".to_string());
    let extension =
        pnpm_config::PackageExtension { dependencies: Some(deps), ..Default::default() };
    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    fs::create_dir_all(&config.modules_dir).unwrap();
    let mut extensions = indexmap::IndexMap::new();
    extensions.insert("foo".to_string(), extension);
    config.package_extensions = Some(extensions);
    let config = config.leak();

    // Cached state recorded a different `dep-a` version for `foo`.
    let mut stale_config = Config::new();
    stale_config.modules_dir = config.modules_dir.clone();
    let mut deps = std::collections::BTreeMap::new();
    deps.insert("dep-a".to_string(), "2.0.0".to_string());
    let mut extensions = indexmap::IndexMap::new();
    extensions.insert(
        "foo".to_string(),
        pnpm_config::PackageExtension { dependencies: Some(deps), ..Default::default() },
    );
    stale_config.package_extensions = Some(extensions);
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
/// Drift in `dedupeDirectDeps` invalidates the cached state. The
/// setting steers which symlinks each non-root workspace project's
/// `node_modules/` ends up with, flipping it changes the on-disk
/// shape, so the fast path can't reuse the previous install.
#[test]
fn returns_skipped_when_dedupe_direct_deps_drifts() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let manifest_path = workspace_root.join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    let manifest = PackageManifest::from_path(manifest_path).unwrap();

    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    fs::create_dir_all(&config.modules_dir).unwrap();
    config.dedupe_direct_deps = true;
    let config = config.leak();

    let mut stale_config = Config::new();
    stale_config.modules_dir = config.modules_dir.clone();
    stale_config.dedupe_direct_deps = false;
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
/// State written by pnpm with a field pacquet doesn't read or
/// consume during install (e.g. `packageExtensions`,
/// `excludeLinksFromLockfile`) does NOT trip the settings-drift gate.
/// Pacquet ignores those fields because its install pipeline
/// doesn't react to them, invalidating the fast path on a value
/// pacquet can't actually consume would force a redundant reinstall
/// every time a user runs `pnpm install` after `pnpm install` in
/// the same project, which is the scenario the vlt benchmark
/// exercises.
#[test]
fn returns_up_to_date_when_state_carries_unported_pnpm_settings() {
    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    let manifest_path = workspace_root.join("package.json");
    fs::write(&manifest_path, r#"{"name":"root","version":"1.0.0"}"#).unwrap();
    let manifest = PackageManifest::from_path(manifest_path).unwrap();
    write_empty_lockfile(workspace_root);

    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    fs::create_dir_all(&config.modules_dir).unwrap();
    let config = config.leak();

    let mut settings =
        current_settings(config, pnpm_config::NodeLinker::Isolated, isolated_included(), None);
    // Populate fields pacquet records but `settings_match` does not
    // compare, to prove a difference on them keeps the fast path.
    // `workspacePackagePatterns` is recorded by pnpm from
    // pnpm-workspace.yaml's `packages:` field, which pacquet
    // tracks via `WorkspaceManifest.packages` instead of this
    // state-file field.
    settings.workspace_package_patterns = Some(vec!["packages/**/*".to_string()]);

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

    let decision = check(
        workspace_root,
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(workspace_root.to_path_buf(), &manifest)],
    );
    assert_eq!(decision, Decision::UpToDate);
}
/// A manifest rewrite that *changes* the dependency fields falls
/// through to the full install.
#[test]
fn returns_skipped_when_touched_manifest_adds_a_dependency() {
    let (dir, config) = setup_content_check_project();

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
}
#[test]
fn run_gate_converges_after_a_same_millisecond_mtime_collision() {
    assert_deps_status_converges_after_collision(500_000);
}
#[test]
fn run_gate_converges_after_a_whole_second_mtime_collision() {
    assert_deps_status_converges_after_collision(0);
}
/// The subject is compared at nanosecond precision against the
/// millisecond-precise reference, and a whole-second mtime counts its
/// entire second as possibly-after.
#[test]
fn modified_at_or_after_compares_at_nanosecond_precision() {
    let ms = 1_700_000_000_000_i64; // a whole millisecond, in ms
    let ns = ms * 1_000_000; // the same instant, in ns

    // Whole-second (coarse filesystem) mtime: the whole second is possibly-after.
    let coarse = FileMtime { ms, ns, whole_second: true };
    assert!(modified_at_or_after(coarse, ms));
    assert!(modified_at_or_after(coarse, ms + 999));
    // The reference is in a later second: the whole second is before it.
    assert!(!modified_at_or_after(coarse, ms + 1_000));

    // Sub-second mtime exactly on the millisecond boundary: equal is not after.
    let on_boundary = FileMtime { ms, ns, whole_second: false };
    assert!(!modified_at_or_after(on_boundary, ms));
    assert!(!modified_at_or_after(on_boundary, ms + 1));
    assert!(modified_at_or_after(on_boundary, ms - 1));

    // Same millisecond as the reference, half a millisecond later: the
    // millisecond values tie, but the nanosecond mtime does not, so the
    // edit is still seen (the same-millisecond flake this guards against).
    let later_in_same_ms = FileMtime { ms, ns: ns + 500_000, whole_second: false };
    assert!(modified_at_or_after(later_in_same_ms, ms));
}
/// The reproduction command spells the dependency-group flags the way
/// the CLI accepts them
/// ([pnpm/pnpm#14147](https://github.com/pnpm/pnpm/issues/14147)). The
/// table mirrors pnpm's `createInstallArgs` test.
#[test]
fn install_args_reproduce_the_recorded_dependency_groups() {
    let args = |dev: Option<bool>, optional: Option<bool>, production: Option<bool>| {
        let state = WorkspaceState {
            settings: WorkspaceStateSettings { dev, optional, production, ..Default::default() },
            ..Default::default()
        };
        install_args_from_state(&state)
    };

    assert_eq!(args(None, Some(true), Some(true)), ["--prod"]);
    assert_eq!(args(None, Some(false), Some(true)), ["--prod", "--no-optional"]);
    assert_eq!(args(Some(true), Some(true), None), ["--dev"]);
    assert_eq!(args(Some(true), Some(false), None), ["--dev", "--no-optional"]);
    assert_eq!(args(Some(true), Some(true), Some(true)), [] as [&str; 0]);
    assert_eq!(args(Some(true), Some(false), Some(true)), ["--no-optional"]);
}

#[test]
fn install_already_up_to_date_bails_before_walking_projects_when_workspace_state_is_missing() {
    use crate::{
        UpToDateFastPathCheck,
        install_already_up_to_date,
    };
    use pnpm_package_manifest::DependencyGroup;

    let dir = tempdir().unwrap();
    let workspace_root = dir.path();
    fs::write(workspace_root.join("pnpm-workspace.yaml"), "packages:\n  - packages/*\n").unwrap();
    let broken_dir = workspace_root.join("packages/broken");
    fs::create_dir_all(&broken_dir).unwrap();
    fs::write(broken_dir.join("package.json"), "{invalid json").unwrap();

    let manifest_path = workspace_root.join("package.json");
    let manifest = PackageManifest::create_if_needed(manifest_path).unwrap();
    let mut config = Config::new();
    config.modules_dir = workspace_root.join("node_modules");
    let config = config.leak();

    let result = install_already_up_to_date(&UpToDateFastPathCheck {
        config,
        manifest: &manifest,
        dependency_groups: vec![DependencyGroup::Prod],
        node_linker: pnpm_config::NodeLinker::Isolated,
        supported_architectures: None,
    });
    assert_eq!(result.unwrap_err(), "no workspace state on disk");
}
