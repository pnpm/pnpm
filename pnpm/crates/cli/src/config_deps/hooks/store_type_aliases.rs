//! `virtualStoreType` and `enableGlobalVirtualStore` name one setting, so a
//! command-line choice made in either spelling is protected from an
//! `updateConfig` hook that uses the other.

use pnpm_config::Config;
use serde_json::{
    Map,
    Value,
};

const STORE_TYPE_SPELLINGS: [&str; 2] = ["virtualStoreType", "enableGlobalVirtualStore"];

/// Drop the hook's store type when the command line set it.
pub(super) fn drop_cli_store_type(config: &Config, delta: &mut Map<String, Value>) {
    let set_on_cli = STORE_TYPE_SPELLINGS
        .iter()
        .any(|key| config.cli_settings.contains(*key));
    if set_on_cli {
        for key in STORE_TYPE_SPELLINGS {
            delta.remove(key);
        }
    }
}

#[cfg(test)]
mod tests;
