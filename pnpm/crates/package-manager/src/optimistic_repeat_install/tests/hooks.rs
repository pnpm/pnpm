use super::{
    super::deps_status::RunDepsStatus,
    backdate_validated_files,
    check,
    isolated_included,
    setup_fresh_install,
    single_project_deps_status,
    write_state_with_pnpmfiles,
};
use crate::install_state::{
    Decision,
    current_pnpmfiles,
    settings::current_settings,
};
use pnpm_workspace_state::ProjectEntry;
use std::{
    collections::BTreeMap,
    fs,
};

#[test]
fn returns_skipped_when_a_pnpmfile_is_modified() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    let pnpmfile = dir.path().join(".pnpmfile.cjs");
    fs::write(&pnpmfile, "module.exports = {}\n").expect("write pnpmfile");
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
    write_state_with_pnpmfiles(
        dir.path(),
        backdate_validated_files(dir.path()),
        current_settings(config, pnpm_config::NodeLinker::Isolated, isolated_included(), None),
        projects,
        current_pnpmfiles(dir.path(), config),
    );
    fs::write(&pnpmfile, "module.exports = { hooks: {} }\n").expect("modify pnpmfile");

    let decision = check(
        dir.path(),
        config,
        pnpm_config::NodeLinker::Isolated,
        &[(dir.path().to_path_buf(), &manifest)],
    );

    assert!(matches!(
        decision,
        Decision::Skipped { reason } if reason.contains("pnpmfile changed")
    ));
}

#[test]
fn run_gate_and_install_gate_agree_on_a_pnpmfile_edit() {
    let (dir, config, manifest) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    let pnpmfile = dir.path().join(".pnpmfile.cjs");
    fs::write(&pnpmfile, "module.exports = {}\n").expect("write pnpmfile");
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
    write_state_with_pnpmfiles(
        dir.path(),
        backdate_validated_files(dir.path()),
        current_settings(config, pnpm_config::NodeLinker::Isolated, isolated_included(), None),
        projects,
        current_pnpmfiles(dir.path(), config),
    );
    fs::write(&pnpmfile, "module.exports = { hooks: {} }\n").expect("modify pnpmfile");
    let project_manifests = [(dir.path().to_path_buf(), &manifest)];

    assert!(matches!(
        check(dir.path(), config, pnpm_config::NodeLinker::Isolated, &project_manifests),
        Decision::Skipped { reason } if reason.contains("pnpmfile changed")
    ));
    assert!(matches!(
        single_project_deps_status(&dir, config, &project_manifests),
        RunDepsStatus::Outdated { issue, .. } if issue.contains("pnpmfile")
    ));
}

#[test]
fn a_pnpmfile_without_a_digest_needs_a_timestamp_before_validation() {
    let (dir, config, _) =
        setup_fresh_install(pnpm_config::NodeLinker::Isolated, "root", "1.0.0", "");
    let path = dir.path().join(".pnpmfile.cjs");
    fs::write(&path, "module.exports = {}").unwrap();
    let state = pnpm_workspace_state::WorkspaceState {
        pnpmfiles: current_pnpmfiles(dir.path(), config),
        last_validated_timestamp: crate::install_state::file_mtime(&path).unwrap().ns,
        ..Default::default()
    };
    assert!(super::super::pnpmfiles_drift(dir.path(), config, &state).is_some());
}
