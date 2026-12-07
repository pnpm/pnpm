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
///
/// Reads the build policy only for the global virtual store, the one layout
/// whose slots depend on it.
pub(crate) fn lockfile_layout(
    config: &Config,
    lockfile_dir: &Path,
    lockfile: &Lockfile,
) -> miette::Result<VirtualStoreLayout> {
    let allow_build_policy = config.enable_global_virtual_store
        .then(|| AllowBuildPolicy::from_config(config))
        .transpose()
        .into_diagnostic()?;
    let layout = virtual_store_layout_for_lockfile(
        config,
        lockfile,
        allow_build_policy.as_ref(),
        Some(lockfile_dir),
    );
    validate_virtual_store_slot_containment(lockfile.snapshots.as_ref(), &layout)
        .into_diagnostic()?;
    Ok(layout)
}
