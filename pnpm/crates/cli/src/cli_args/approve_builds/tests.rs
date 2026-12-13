use super::{
    ApproveBuildsError,
    partition_params,
    validate_params,
};

fn pending(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

fn params(args: &[&str]) -> Vec<String> {
    args.iter()
        .map(|arg| (*arg).to_string())
        .collect()
}

fn approve_builds_error(report: miette::Report) -> ApproveBuildsError {
    report.downcast::<ApproveBuildsError>().expect("an approve-builds error")
}

#[test]
fn splits_approved_and_denied() {
    let partition = partition_params(&params(&["foo", "!bar"]), &pending(&["foo", "bar"]));
    assert_eq!(partition.approved, vec!["foo".to_string()]);
    assert_eq!(partition.denied, vec!["bar".to_string()]);
    assert!(partition.unknown.is_empty());
}

#[test]
fn reports_an_unknown_approved_package_as_pre_emptive() {
    let partition = partition_params(&params(&["nope"]), &pending(&["foo"]));
    assert_eq!(partition.approved, vec!["nope".to_string()]);
    assert!(partition.denied.is_empty());
    assert_eq!(partition.unknown, vec!["nope".to_string()]);
}

#[test]
fn reports_an_unknown_denied_package_as_pre_emptive() {
    let partition = partition_params(&params(&["!nope"]), &pending(&["foo"]));
    assert!(partition.approved.is_empty());
    assert_eq!(partition.denied, vec!["nope".to_string()]);
    assert_eq!(partition.unknown, vec!["nope".to_string()]);
}

#[test]
fn rejects_an_argument_that_names_no_package() {
    for packages in [&["!"][..], &[""][..], &["foo", "!"][..]] {
        let err = validate_params(&params(packages), false).unwrap_err();
        assert!(
            matches!(approve_builds_error(err), ApproveBuildsError::MissingPackage),
            "expected MissingPackage for {packages:?}",
        );
    }
}

#[test]
fn rejects_positional_arguments_with_all() {
    let err = validate_params(&params(&["foo"]), true).unwrap_err();
    assert!(matches!(approve_builds_error(err), ApproveBuildsError::AllWithArgs));
}

/// The approval run records `skills.dirs` in the global `config.yaml` after
/// its config was loaded, so the overlay must carry the freshly written value
/// into the linking step. A project's list never reaches it.
#[test]
fn overlays_the_global_configs_skills_dirs() {
    let dir = tempfile::TempDir::new().expect("create temp dir");
    let config_dir = dir.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("create the global config dir");
    std::fs::write(config_dir.join("config.yaml"), "skills:\n  dirs:\n    - .claude/skills\n")
        .expect("write config.yaml");
    std::fs::write(
        dir.path().join("pnpm-workspace.yaml"),
        "permissions:\n  '@pnpm.e2e/with-agent-skills':\n    skills: true\nskills:\n  dirs:\n    - .cursor/skills\n",
    )
    .expect("write pnpm-workspace.yaml");
    let config = pnpm_config::Config { config_dir: Some(config_dir), ..Default::default() };

    let approved = super::ApprovalStore::Workspace(dir.path())
        .config_with_approvals(&config)
        .expect("lay the approvals over the config");

    assert_eq!(approved.skills_dirs.as_deref(), Some([".claude/skills".to_string()].as_slice()));
    assert_eq!(
        approved.allow_skills.get("@pnpm.e2e/with-agent-skills").cloned(),
        Some(pnpm_config::SkillsPermission::All(true)),
    );
}

#[test]
fn a_version_denial_drops_only_the_keys_it_fully_covers() {
    let mut config = pnpm_config::Config::default();
    config.allow_builds.insert("pinned@1.0.0".to_string(), false);
    config.allow_builds.insert("only@1.0.0".to_string(), false);
    let ignored = ["pinned@1.0.0", "pinned@2.0.0", "only@1.0.0"].map(|dep_path| {
        pnpm_modules_yaml::DepPath::from(dep_path.to_string())
    });
    let modules = pnpm_modules_yaml::Modules {
        ignored_builds: Some(indexmap::IndexSet::from(ignored)),
        ..Default::default()
    };
    let mut names = vec!["pinned".to_string(), "only".to_string()];

    super::retain_undecided_builds(&mut names, Some(&modules), &config)
        .expect("exclude denied builds");

    assert_eq!(names, vec!["pinned".to_string()]);
}

/// The legacy decisions move out of the file that holds them, which may be
/// one the global packages directory's `pnpm-workspace.yaml` includes.
#[test]
fn moving_the_legacy_global_decisions_empties_the_file_that_owns_them() {
    let config_dir = tempfile::TempDir::new().expect("config dir");
    let global_pkg_dir = tempfile::TempDir::new().expect("global packages dir");
    std::fs::write(
        global_pkg_dir.path().join("pnpm-workspace.yaml"),
        "include:\n  ./permissions.yaml: [permissions]\n",
    )
    .expect("write the legacy manifest");
    std::fs::write(
        global_pkg_dir.path().join("permissions.yaml"),
        "permissions:\n  esbuild:\n    build: true\n",
    )
    .expect("write the included file");
    let store = super::ApprovalStore::GlobalPackages(super::GlobalPackagesStore {
        config_dir: config_dir.path(),
        global_pkg_dir: global_pkg_dir.path(),
    });

    store
        .write_allow_builds([("sharp", false)])
        .expect("record the decision");

    assert_eq!(
        std::fs::read_to_string(config_dir.path().join("config.yaml")).expect("read config.yaml"),
        "globalPackagesConfig:\n  permissions:\n    esbuild:\n      build: true\n    sharp:\n      build: false\n",
    );
    let included =
        std::fs::read_to_string(global_pkg_dir.path().join("permissions.yaml")).unwrap_or_default();
    assert!(!included.contains("esbuild"), "the moved decision should leave: {included}");
}

/// A config dependency that owns the legacy build decisions keeps them, and
/// they are not copied above it, where they would outlive its own changes.
#[test]
fn a_package_owned_legacy_build_policy_stays_with_its_package() {
    let config_dir = tempfile::TempDir::new().expect("config dir");
    let global_pkg_dir = tempfile::TempDir::new().expect("global packages dir");
    let manifest = global_pkg_dir.path().join("pnpm-workspace.yaml");
    let original = "configDependencies:\n  policy: 1.0.0\ninclude:\n  policy: [permissions]\n";
    std::fs::write(&manifest, original).expect("write the legacy manifest");
    let policy = global_pkg_dir.path().join("node_modules/.pnpm-config/policy");
    std::fs::create_dir_all(&policy).expect("create the config dependency");
    std::fs::write(
        policy.join("package.json"),
        r#"{"name":"policy","pnpm":{"config":"config.yaml"}}"#,
    )
    .expect("write its manifest");
    std::fs::write(policy.join("config.yaml"), "permissions:\n  esbuild:\n    build: true\n")
        .expect("write its settings");
    let store = super::ApprovalStore::GlobalPackages(super::GlobalPackagesStore {
        config_dir: config_dir.path(),
        global_pkg_dir: global_pkg_dir.path(),
    });

    store
        .write_allow_builds([("sharp", false)])
        .expect("record the decision");

    assert_eq!(std::fs::read_to_string(&manifest).expect("read the legacy manifest"), original);
    assert_eq!(
        std::fs::read_to_string(config_dir.path().join("config.yaml")).expect("read config.yaml"),
        "globalPackagesConfig:\n  permissions:\n    sharp:\n      build: false\n",
        "a decision the package owns must not be copied above it",
    );
}
