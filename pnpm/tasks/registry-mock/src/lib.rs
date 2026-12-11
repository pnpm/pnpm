#![expect(clippy::print_stderr, reason = "developer tool, not part of the pnpm binary")]
#![expect(
    clippy::missing_panics_doc,
    reason = "only benchmark tasks depend on this crate, and its helpers fail the run by panicking"
)]

pub use dirs::*;
pub use mock_instance::*;
pub use pick_port::*;
pub use pnpr_command::*;
pub use port_to_url::npm_registry_url;
pub use registry_anchor::*;
pub use registry_info::*;
pub use seed_storage::{
    runtime_cache,
    runtime_config_dir,
    runtime_hosted_storage,
    runtime_metadata_path,
    seed_runtime_storage,
};

mod dirs;
mod mock_instance;
mod pick_port;
mod pnpr_command;
mod port_to_url;
mod process_kill;
mod registry_anchor;
mod registry_info;
mod seed_storage;
