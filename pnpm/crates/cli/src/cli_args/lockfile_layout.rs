use miette::IntoDiagnostic;
use pnpm_config::Config;
use pnpm_deps_restorer::VirtualStoreLayout;
use pnpm_lockfile::Lockfile;
use pnpm_package_manager::{
    AllowBuildPolicy,
    validate_virtual_store_slot_containment,
    virtual_store_layout_for_lockfile,
};
use std::path::Path;

/// Where each locked package's files live, checked to sit inside the
/// virtual store.
pub(crate) fn lockfile_layout(
    config: &Config,
    lockfile_dir: &Path,
    lockfile: &Lockfile,
) -> miette::Result<VirtualStoreLayout> {
    let allow_build_policy = AllowBuildPolicy::from_config(config).into_diagnostic()?;
    let layout = virtual_store_layout_for_lockfile(
        config,
        lockfile,
        Some(&allow_build_policy),
        Some(lockfile_dir),
    );
    validate_virtual_store_slot_containment(lockfile.snapshots.as_ref(), &layout)
        .into_diagnostic()?;
    Ok(layout)
}
