use super::error_log;
use pnpm_package_manager::InstallError;
use pnpm_reporter::RemediationHint;

#[test]
fn frozen_install_errors_that_need_a_new_lockfile_share_the_update_hint() {
    for error in [
        InstallError::LockfileConfigMismatch { setting: "overrides" },
        InstallError::InconsistentPatchHash,
        InstallError::UncheckablePatchHash,
        InstallError::NoImporter { importer_id: "packages/example".into() },
    ] {
        let log = error_log(&miette::Report::new(error));
        assert!(matches!(log.hint, Some(RemediationHint::UpdateLockfile(_))), "{log:?}");
    }
}
