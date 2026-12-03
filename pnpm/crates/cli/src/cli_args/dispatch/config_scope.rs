//! Which config a command loads.

use super::configuration::{
    ConfigTarget,
    RunAnchors,
    StoreUse,
};
use crate::cli_args::config_warnings::ConfigWarnings;
use pnpm_config::CommandTarget;

/// Which config a command loads: the one anchored at `--dir`, or the one
/// anchored at the pnpm home, with or without the `globalPackagesConfig` settings.
#[derive(Clone, Copy)]
pub(super) enum ConfigScope {
    Dir,
    Dlx,
    PnpmHome,
    GlobalPackages,
}

impl ConfigScope {
    pub(super) fn target(
        self,
        anchors: &RunAnchors,
        store_use: StoreUse,
        warnings: ConfigWarnings,
    ) -> ConfigTarget<'_> {
        let is_global = matches!(self, Self::PnpmHome | Self::GlobalPackages);
        let command_target = match self {
            Self::GlobalPackages => CommandTarget::GlobalPackages,
            Self::Dlx => CommandTarget::Dlx,
            Self::Dir | Self::PnpmHome => CommandTarget::Project,
        };
        let anchor = if is_global { &anchors.global_config } else { &anchors.dir };
        // The pnpm home is where the user's own settings live, not a
        // project, so its `pnpm-workspace.yaml` and the ones above it are
        // not read.
        let skips_workspace = matches!(self, Self::PnpmHome);
        ConfigTarget { anchor, is_global, skips_workspace, command_target, store_use, warnings }
    }
}
