use super::{
    super::{
        ResolveDependencyTreeError,
        SkippedOptionalDependency,
        reuse::wanted_lockfile_contains_satisfying_entry,
        tree_ctx::TreeCtx,
    },
    ChildEdge,
    level_walk::pkgs_info_from_ids,
};
use pnpm_resolving_resolver_base::{
    ResolveOptions,
    WantedDependency,
};

/// Whether dropping a failed optional edge reaches the
/// `skipped_optional_log` hook. A cached probe resolves the same edge the
/// uncached pass already reported, so only one of them tells the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SkippedOptionalReport {
    Emit,
    Suppress,
    /// The edge is resolved only to read its manifest. It is dropped as an
    /// optional edge would be, optional or not, without a report.
    Detached,
}

/// A resolution failure inside an optional subtree drops the edge instead of
/// failing the install. On an optional edge the edge alone is dropped. On a
/// regular edge below an optional one, the parent package is recorded as
/// broken: once the walk is done, the nearest optional dependency above it is
/// dropped and reported with it, or the install fails if a regular path
/// reaches it (see [`fn@crate::resolve_workspace`]).
///
/// Two failures of an optional edge still fail the install, unless platform
/// pruning drops the optional package that declares the edge:
///
/// - The edge is declared by a project or a local package. Its owner can
///   correct the manifest, and a frozen install rejects a lockfile that lacks
///   the dependency. A platform exclusion is not such a failure.
/// - The wanted lockfile holds a satisfying entry, since the silent skip
///   would erase the locked entries (see
///   [`fn@wanted_lockfile_contains_satisfying_entry`]).
///
/// `Ok(())` means the edge is dropped; every other failure propagates.
pub(super) fn drop_failed_edge(
    ctx: &TreeCtx,
    wanted: &WantedDependency,
    edge: &ChildEdge<'_>,
    opts: &ResolveOptions,
    err: ResolveDependencyTreeError,
    report: SkippedOptionalReport,
) -> Result<(), ResolveDependencyTreeError> {
    let optional = wanted.optional.unwrap_or(false) || report == SkippedOptionalReport::Detached;
    let broken_parent = edge.ancestor_ids
        .last()
        .filter(|_| !optional && edge.parent_optional);
    if !(optional || broken_parent.is_some()) || !is_droppable_resolve_error(&err) {
        return Err(with_dependency_context(ctx, wanted, edge, opts, err));
    }
    if let Some(wrap) = unskippable_failure(ctx, wanted, edge, report, &err) {
        let error = wrap(with_dependency_context(ctx, wanted, edge, opts, err));
        let parent = edge.ancestor_ids.last().filter(|_| edge.parent_optional);
        return ctx.workspace.defer_locked_branch_failure(parent, wanted.alias.as_deref(), error);
    }
    if let Some(parent) = broken_parent {
        ctx.workspace.record_broken_package(
            parent,
            wanted.alias.as_deref().unwrap_or_default(),
            err,
        );
        return Ok(());
    }
    if report == SkippedOptionalReport::Emit {
        report_skipped_optional(ctx, wanted, edge, opts, &err);
    }
    Ok(())
}

fn report_skipped_optional(
    ctx: &TreeCtx,
    wanted: &WantedDependency,
    edge: &ChildEdge<'_>,
    opts: &ResolveOptions,
    err: &ResolveDependencyTreeError,
) {
    if let Some(log) = ctx.workspace.hooks.skipped_optional_log.as_ref() {
        log(SkippedOptionalDependency {
            details: err.to_string(),
            name: wanted.alias.clone(),
            version: wanted.alias
                .is_some()
                .then(|| wanted.bare_specifier.clone())
                .flatten(),
            bare_specifier: wanted.bare_specifier.clone().unwrap_or_default(),
            parents: pkgs_info_from_ids(ctx, edge.ancestor_ids),
            prefix: opts.project.project_dir.display().to_string(),
        });
    }
}

/// How to raise `err` when it is one of the failures [`drop_failed_edge`]
/// does not skip, `None` when the edge may be dropped.
fn unskippable_failure(
    ctx: &TreeCtx,
    wanted: &WantedDependency,
    edge: &ChildEdge<'_>,
    report: SkippedOptionalReport,
    err: &ResolveDependencyTreeError,
) -> Option<fn(ResolveDependencyTreeError) -> ResolveDependencyTreeError> {
    if is_locally_declared_failure(wanted, edge, report, err) {
        return Some(std::convert::identity);
    }
    (!matches!(err, ResolveDependencyTreeError::ExcludedPlatform(_))
        && wanted_lockfile_contains_satisfying_entry(ctx, wanted))
    .then_some(|error| ResolveDependencyTreeError::LockedOptionalResolutionFailure(Box::new(error)))
}

/// Whether `err` is a failure to resolve an optional edge that a project or
/// a local package declares.
fn is_locally_declared_failure(
    wanted: &WantedDependency,
    edge: &ChildEdge<'_>,
    report: SkippedOptionalReport,
    err: &ResolveDependencyTreeError,
) -> bool {
    wanted.optional.unwrap_or(false)
        && edge.parent_origin.non_local_id().is_none()
        && report != SkippedOptionalReport::Detached
        && !matches!(err, ResolveDependencyTreeError::ExcludedPlatform(_))
}

/// Hook errors keep aborting even for optional edges.
pub(super) fn is_droppable_resolve_error(err: &ResolveDependencyTreeError) -> bool {
    matches!(
        err,
        ResolveDependencyTreeError::ExcludedPlatform(_)
            | ResolveDependencyTreeError::Resolve(_)
            | ResolveDependencyTreeError::NoMatchingVersion(_)
            | ResolveDependencyTreeError::OverrideNoMatchingVersion(_)
            | ResolveDependencyTreeError::RegistryResponse(_)
            | ResolveDependencyTreeError::GitResolve(_)
            | ResolveDependencyTreeError::UnsupportedProtocol(_)
            | ResolveDependencyTreeError::Pick(_)
            | ResolveDependencyTreeError::Workspace(_)
            | ResolveDependencyTreeError::SpecNotSupported { .. },
    )
}

fn with_dependency_context(
    ctx: &TreeCtx,
    wanted: &WantedDependency,
    edge: &ChildEdge<'_>,
    opts: &ResolveOptions,
    source: ResolveDependencyTreeError,
) -> ResolveDependencyTreeError {
    // The override entry, not the dependency path, is what the user has to fix.
    if matches!(
        source,
        ResolveDependencyTreeError::OverrideNoMatchingVersion(_)
            | ResolveDependencyTreeError::LocalSubdepNotAllowed { .. },
    ) {
        return source;
    }
    ResolveDependencyTreeError::DependencyContext(super::super::DependencyResolutionError {
        alias: wanted.alias.clone().unwrap_or_default(),
        specifier: wanted.bare_specifier.clone().unwrap_or_default(),
        parents: pkgs_info_from_ids(ctx, edge.ancestor_ids),
        prefix: opts.project.project_dir.display().to_string(),
        source: Box::new(source),
    })
}
