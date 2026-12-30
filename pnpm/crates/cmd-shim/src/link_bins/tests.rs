#![allow(
    clippy::disallowed_methods,
    reason = "test setup starts processes the executor does not run"
)]

#[cfg(windows)]
mod windows_native;

mod runtime_removing_bin_entries_preserves;

mod runtime_resolved_location_matches_canonicalize;

mod files;

mod native_executable;

mod behavior;

mod refresh;

mod dependencies;

mod manifests;

mod workspace_settings;

mod security;

mod shebang_env;

#[cfg(unix)]
mod concurrent_links;

#[cfg(unix)]
mod relocatable;

#[cfg(unix)]
mod relocation_validation;

#[cfg(unix)]
mod permissions;
