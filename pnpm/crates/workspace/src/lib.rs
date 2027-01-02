//! Workspace discovery and project enumeration.
//!
//! Responsibilities, kept in separate private modules while
//! keeping the public surface flat:
//!
//! - Root finding: locate the workspace dir (`pnpm-workspace.yaml`).
//!   Public entry point: [`find_workspace_dir`].
//! - `manifest`, parse `packages:` (plus catalog skeletons).
//!   Public entry point: [`read_workspace_manifest`].
//! - `projects`, glob-expand `packages:` into [`Project`]s.
//!   Public entry point: [`find_workspace_projects`].

pub mod map_settings;

pub use api::{
    EnvVarOs,
    Host,
};
pub use importer_id::importer_id_from_root_dir;
pub use include::{
    Delegation,
    FETCH_FIELD_ALIASES,
    INCLUDE_KEY,
    Include,
    IncludeError,
    IncludeSource,
    LOCKFILE_FIELD_ALIASES,
    Ownership,
    PackageEntry,
    SCRIPTS_FIELD_ALIASES,
    SETTINGS_FORBIDDEN_TO_PACKAGES,
    SettingOwner,
    SettingSlot,
    VIRTUAL_STORE_FIELD_ALIASES,
    WorkspaceIncludes,
    WorkspaceManifestDocument,
    canonical_setting_name,
    config_dependency_dir,
    is_cleared_by_null,
    load_workspace_manifest_document,
    merge_local_includes,
    read_validated_config_entry,
    read_workspace_manifest_document,
    rebase_path,
    rebase_setting,
    rebase_specifier,
};
pub use inventory::{
    FindWorkspaceInventoryError,
    WorkspaceInventory,
    find_workspace_inventory,
};
pub use manifest::{
    InvalidWorkspaceManifestError,
    ReadWorkspaceManifestError,
    WORKSPACE_MANIFEST_FILENAME,
    WorkspaceManifest,
    parse_workspace_manifest,
    read_workspace_manifest,
    workspace_package_patterns,
};
pub use project_manifest::{
    ReadProjectManifestError,
    ReadProjectManifestOnlyError,
    project_manifest_path,
    read_exact_project_manifest,
    read_project_manifest_only,
    read_project_name,
    safe_read_project_manifest_only,
    try_read_project_manifest,
};
pub use projects::{
    DiscoveryKey,
    FindWorkspaceProjectsError,
    FindWorkspaceProjectsOpts,
    Project,
    ProjectManifestPaths,
    belongs_to_workspace,
    find_workspace_project_manifests,
    find_workspace_projects,
    find_workspace_projects_no_check,
    is_workspace_project_dir,
    needs_package_patterns,
    read_workspace_projects,
};
pub use root_finder::{
    BadWorkspaceManifestNameError,
    FindWorkspaceDirError,
    WORKSPACE_DIR_ENV_VARS,
    find_workspace_dir,
    find_workspace_dir_from_env,
    workspace_dir_from_env,
};
pub use settings_coverage::RootSettings;

mod api;
mod directory_patterns;
mod importer_id;
mod include;
mod inventory;
mod manifest;
mod project_manifest;
mod projects;
mod root_finder;
mod settings_coverage;
