//! Options of the allocator the binary installs.
//!
//! The `cfg` is the one on the `#[global_allocator]` in `src/bin/main.rs`.

#[cfg(all(
    any(target_os = "linux", target_os = "macos", target_os = "windows"),
    any(target_arch = "x86_64", target_arch = "aarch64"),
))]
mod mimalloc;
#[cfg(not(all(
    any(target_os = "linux", target_os = "macos", target_os = "windows"),
    any(target_arch = "x86_64", target_arch = "aarch64"),
)))]
mod system;

#[cfg(all(
    any(target_os = "linux", target_os = "macos", target_os = "windows"),
    any(target_arch = "x86_64", target_arch = "aarch64"),
))]
pub(crate) use mimalloc::{
    shorten_purge_delay,
    trace_purge_delay,
};
#[cfg(not(all(
    any(target_os = "linux", target_os = "macos", target_os = "windows"),
    any(target_arch = "x86_64", target_arch = "aarch64"),
)))]
pub(crate) use system::{
    shorten_purge_delay,
    trace_purge_delay,
};
