//! [`create_exportable_manifest`] turns a project's on-disk manifest
//! into the manifest that ships inside a published tarball: obfuscation
//! of pnpm-internal fields, `workspace:` / `catalog:` / `jsr:`
//! specifier rewriting, `publishConfig` hoisting, optional README
//! embedding, and the final `transform` normalization. The two
//! [`replace_workspace_protocol`] / [`replace_workspace_protocol_peer_dependency`]
//! helpers are also exposed directly for callers that only need the
//! workspace-protocol rewrite.

pub use create::{
    CreateExportableManifestError,
    CreateExportableManifestOptions,
    create_exportable_manifest,
    finalize_exportable_manifest,
    override_publish_config,
    prepare_exportable_manifest,
    read_readme_file,
};
pub use private_dependency::{
    PrivateWorkspaceDependencies,
    PrivateWorkspaceDependencyError,
    private_workspace_dependencies,
};
pub use replace::{
    CannotResolveReason,
    CannotResolveWorkspaceProtocolError,
    ReplaceWorkspaceProtocolError,
    WorkspacePackageLookup,
    WorkspacePackageManifest,
    replace_workspace_protocol,
    replace_workspace_protocol_peer_dependency,
};
pub use repository::normalize_repository;
pub use transform::TransformError;

mod create;
mod private_dependency;
mod replace;
mod repository;
mod transform;

#[cfg(test)]
mod tests;
