use super::{
    super::{
        Decision,
        current_pnpmfiles,
    },
    RunDepsStatus,
    backdate_validated_files,
    check,
    isolated_included,
    setup_fresh_install,
    single_project_deps_status,
    write_state_with_pnpmfiles,
};
use crate::install_state::settings::current_settings;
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

/// A pnpmfile edit is not on any gate's ignore list, so the run gate and the
/// install fast path agree: both refuse, through the same `decide()`.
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
