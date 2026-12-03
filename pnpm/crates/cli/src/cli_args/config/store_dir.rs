use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::is_writable_global_store_dir;
use serde_json::Value;

/// `pnpm config set --global` was given a relative `storeDir`, which the
/// load of the global `config.yaml` would reject.
#[derive(Debug, Display, Error, Diagnostic)]
#[display("The global storeDir cannot be the relative path {value:?}")]
#[diagnostic(
    code(ERR_PNPM_RELATIVE_STORE_DIR),
    help("Set it to an absolute path or to a path that starts with ~/.")
)]
pub struct RelativeGlobalStoreDirError {
    value: String,
}

/// Refuse to write `value` as the global `storeDir` when it is relative.
pub(super) fn reject_relative_global_store_dir(
    camel_key: &str,
    value: &Value,
) -> Result<(), RelativeGlobalStoreDirError> {
    match value.as_str() {
        Some(store_dir) if camel_key == "storeDir" && !is_writable_global_store_dir(store_dir) => {
            Err(RelativeGlobalStoreDirError { value: store_dir.to_owned() })
        }
        _ => Ok(()),
    }
}
