//! Cargo-compatible dependency resolution for pnpm.

#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]

pub use discovery::{
    IndexDiscovery,
    missing_index_names,
    missing_index_names_with_preferences,
};
pub use freshness::verify_lockfile;
pub use metadata::{
    git_dependency_sources,
    resolve_inputs,
};
pub use model::CancelError;
pub use registry::{
    CRATES_IO_SOURCE,
    CRATES_IO_SPARSE_INDEX,
    IndexRelease,
    download_url,
    exact_release,
    index_prefix,
    is_crates_io,
    latest_matching_version,
    latest_version,
    matching_releases,
    missing_features,
    patches_crates_io,
    registry_source,
    serves_registry,
    sparse_source,
};
pub use resolution::{
    resolve_lockfile,
    resolve_lockfile_until,
    resolve_lockfile_until_with_preferences,
    resolve_lockfile_with_preferences,
};

mod discovery;
mod features;
mod freshness;
mod lockfile;
mod metadata;
mod model;
mod packages;
mod preferences;
mod registry;
mod resolution;

#[cfg(test)]
mod tests;
