//! Native workspace release management: the engine behind `pnpm change` and
//! the bare `pnpm version -r`. Reads and writes changesets-compatible change
//! intents from `.changeset/*.md`, assembles a release plan (direct bumps,
//! dependent propagation through materialized `workspace:` ranges, fixed
//! groups, per-package release lanes), and applies it (manifest version
//! updates, changelog composition, the consumed-intents ledger, and
//! intent-file cleanup).
//!
//! The TypeScript counterpart is `@pnpm/releasing.versioning`
//! ([`pnpm11/releasing/versioning`](https://github.com/pnpm/pnpm/tree/664d81d95b84d7fca2f91f737c5ab56e3784a81e/pnpm11/releasing/versioning)); the two must stay behaviorally identical.
//! See the native monorepo versioning RFC:
//! <https://github.com/pnpm/rfcs/pull/18>.

pub use apply::{
    AppliedRelease,
    ReleaseNotesOptions,
    apply_release_plan,
};
pub use changelog::{
    compose_changelog_section,
    composed_changelog_section,
    format_list_item,
    holds_list_item,
    list_item_continuations,
    prepend_changelog_section,
    render_changelog,
};
pub use error::VersioningError;
pub use intents::{
    CHANGES_DIR,
    ChangeIntent,
    IntentBumpType,
    format_change_intent,
    parse_change_intent,
    read_change_intents,
    write_change_intent,
};
pub use ledger::{
    LEDGER_FILENAME,
    Ledger,
    LedgerEntry,
    PackageConsumption,
    append_to_ledger,
    build_consumption_index,
    normalize_project_dir,
    read_ledger,
};
pub use notes::publication_entry_lists;
pub use parked_publication::{
    ParkedPublication,
    read_parked_publications,
    remove_parked_publication,
    write_parked_publication,
};
pub use pending::{
    PENDING_CHANGELOGS_DIR,
    list_pending_changelogs,
    pending_changelog_path,
    read_pending_changelog,
    remove_pending_changelog,
    write_pending_changelog,
};
pub use plan::{
    AssembleReleasePlanOptions,
    DependencyField,
    DependencyUpdate,
    ManifestDependency,
    PlannedRelease,
    ProjectRefIndex,
    ReleaseCause,
    ReleasePlan,
    ReleaseVersion,
    VersioningInvariantCode,
    VersioningInvariantViolation,
    WorkspaceProject,
    assemble_release_plan,
    check_versioning_invariants,
    index_project_refs,
    is_dir_ref,
    materialize_workspace_range,
    to_project_dir,
    unpublished_private_project_dirs,
    validate_versioning_lanes,
};
pub use settings::{
    ChangelogSettings,
    ChangelogStorage,
    EpicSettings,
    ReleaseBumpType,
    VersioningSettings,
    changelog_storage,
    is_valid_lane_name,
};

mod apply;
mod changelog;
mod error;
mod human_id;
mod intents;
mod ledger;
mod notes;
mod parked_publication;
mod pending;
mod plan;
mod settings;
