#![cfg_attr(dylint_lib = "perfectionist", feature(register_tool))]
#![cfg_attr(dylint_lib = "perfectionist", register_tool(perfectionist))]
//! Bin field parsing and command-shim generation. Concerns:
//!
//! - Parsing the `bin` (and `directories.bin`) field of a package's
//!   `package.json` into a list of `(name, path)` commands.
//! - Orchestrating the per-`node_modules` linking pass and the conflict
//!   resolution between bins of the same name.
//! - Generating the actual shim file contents.

pub use bin_resolver::*;
pub use capabilities::*;
#[cfg(target_os = "wasi")]
pub use executable_link::replace_script;
pub use executable_link::{
    hard_link_executable,
    replace_executable,
};
pub use link_bins::*;
pub use native_shim::{
    ShimTarget,
    native_shim_executable_path,
    native_shim_name,
    native_shim_target_file_name,
    native_shim_target_path,
    read_native_shim_target,
    write_native_shim_target,
};
pub use shim::*;

mod bin_resolver;
mod capabilities;
mod executable_link;
mod link_bins;
mod native_shim;
mod path_util;
mod shim;
