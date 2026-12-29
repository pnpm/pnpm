//! Reconcile what the previous install left in the importers' trees before
//! the link passes write the new one.

use super::{
    LinkPhaseError,
    LinkPhaseInputs,
    hoist_links::PlannedHoist,
};
use crate::{
    ExtraneousEntries,
    SkippedSnapshots,
    prune_extraneous_deps::PruneLayout,
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    Reporter,
    StatsLog,
    StatsMessage,
};

pub(super) fn prune_importer_tree<Reporter: self::Reporter>(
    inputs: &LinkPhaseInputs<'_>,
    skipped: &SkippedSnapshots,
    hoist: &PlannedHoist,
) -> Result<(), LinkPhaseError> {
    let config = inputs.ctx.config;
    let previous = match inputs.graph.current_lockfile {
        Some(lockfile) => {
            crate::PreviousInstall { lockfile, skipped: inputs.prior.previously_skipped }
        }
        None => crate::PreviousInstall { lockfile: inputs.graph.lockfile, skipped },
    };
    let wanted_hoisted = hoist.plan.as_ref().map(|plan| &plan.result.hoisted_dependencies);
    let removed_count = crate::PruneStaleModules {
        config,
        workspace_root: inputs.ctx.workspace_root,
        wanted_lockfile: inputs.graph.lockfile,
        previous,
        prior_hoisted_dependencies: inputs.prior.hoisted_dependencies,
        wanted_hoisted_dependencies: wanted_hoisted,
        linked: crate::LinkedDirectDeps {
            included_groups: inputs.projects.dependency_groups,
            skipped,
        },
        prune_orphans: inputs.prior.prune.orphans,
    }
    .run::<Reporter>()
    .map_err(LinkPhaseError::PruneStaleModules)?;
    prune_extraneous_entries::<Reporter>(inputs, hoist)?;
    Reporter::emit(&LogEvent::Stats(StatsLog {
        level: LogLevel::Debug,
        message: StatsMessage::Removed {
            prefix: inputs.ctx.requester.to_owned(),
            removed: removed_count,
        },
    }));

    Ok(())
}

pub(super) fn prune_extraneous_entries<Reporter: self::Reporter>(
    inputs: &LinkPhaseInputs<'_>,
    hoist: &PlannedHoist,
) -> Result<(), LinkPhaseError> {
    match inputs.prior.prune.extraneous {
        ExtraneousEntries::Keep => return Ok(()),
        ExtraneousEntries::RemoveInstalled | ExtraneousEntries::RemoveAll => {}
    }
    crate::prune_extraneous_deps::PruneExtraneousDirectDeps {
        config: inputs.ctx.config,
        workspace_root: inputs.ctx.workspace_root,
        wanted_lockfile: inputs.graph.lockfile,
        extraneous: inputs.prior.prune.extraneous,
        layout: if inputs.ctx.is_hoisted() {
            PruneLayout::Hoisted { prior: inputs.prior.hoisted_dependencies }
        } else {
            PruneLayout::VirtualStore {
                hoisted: hoist.plan.as_ref().map(|plan| &plan.result.hoisted_dependencies),
                public_targets: hoist.public_targets.as_ref(),
            }
        },
        manifests: inputs.projects.manifests,
        included_groups: inputs.projects.dependency_groups,
        selected_importer_ids: inputs.prior.prune.importer_ids,
    }
    .run::<Reporter>()
    .map_err(LinkPhaseError::PruneStaleModules)
}
