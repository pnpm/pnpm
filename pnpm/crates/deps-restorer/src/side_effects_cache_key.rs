//! What a project's `sideEffectsCache.key` makes of the side-effects cache
//! key, the global-virtual-store slots and the remote input key of its
//! dependency builds.

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::Config;

/// The two parts of a build's keys that a project configures. The default
/// changes no key.
///
/// Every site that keys a build reads one value from
/// [`SideEffectsCacheKey::from_config`] after `updateConfig` has run, so the
/// install, the rebuild and the store commands agree on it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SideEffectsCacheKey {
    /// `sideEffectsCache.key.excludeNodeVersion`: the host part is
    /// `<platform>;<arch>`, and the compatibility tags of the remote tier
    /// have no Node.js dimension.
    pub exclude_node_version: bool,
    /// The [`pnpm_graph_hasher::calc_env_hash`] of the variables
    /// `sideEffectsCache.key.env` lists. `None` when it lists none.
    pub env_hash: Option<String>,
}

impl SideEffectsCacheKey {
    /// Each listed variable is read from pnpm's environment with the
    /// config's `extraEnv` applied over it, the value an install script
    /// receives. [`Self::check`] rejects the names whose value pnpm replaces
    /// for a script.
    #[must_use]
    pub fn from_config(config: &Config) -> Self {
        let names = config.side_effects_cache_key_env();
        let env_hash = (!names.is_empty()).then(|| {
            let values: Vec<(&str, Option<String>)> = names
                .iter()
                .map(|name| {
                    (name.as_str(), pnpm_executor::configured_env_value(&config.extra_env, name))
                })
                .collect();
            pnpm_graph_hasher::calc_env_hash(
                values
                    .iter()
                    .map(|(name, value)| (*name, value.as_deref())),
            )
        });
        SideEffectsCacheKey {
            exclude_node_version: config.side_effects_cache_exclude_node_version(),
            env_hash,
        }
    }

    /// Reject a `sideEffectsCache.key.env` entry whose value in a script
    /// comes from pnpm: a name [`pnpm_executor::is_script_reserved_env_name`]
    /// names, or one the install rewrites for its build scripts.
    pub fn check(config: &Config) -> Result<(), SideEffectsCacheKeyError> {
        match config
            .side_effects_cache_key_env()
            .iter()
            .find(|name| pnpm_executor::is_script_reserved_env_name(name) || install_rewrites(name))
        {
            Some(name) => Err(SideEffectsCacheKeyError::ReservedEnvName { name: name.clone() }),
            None => Ok(()),
        }
    }

    /// The host part of the local cache key: `<platform>;<arch>;node<major>`,
    /// or `<platform>;<arch>` under [`Self::exclude_node_version`], which
    /// never calls `node_major`.
    pub fn engine_name(&self, node_major: impl FnOnce() -> Option<u32>) -> Option<String> {
        if self.exclude_node_version {
            return Some(pnpm_graph_hasher::engine_name_without_node(None, None));
        }
        node_major().map(|major| pnpm_graph_hasher::engine_name(major, None, None))
    }

    #[must_use]
    pub fn env_hash(&self) -> Option<&str> {
        self.env_hash.as_deref()
    }
}

/// `NODE_OPTIONS` takes the `nodeOptions` setting and the loaders of the
/// node linker, and `NODE_PATH` takes the `extendNodePath` directories,
/// which hold paths of the workspace.
fn install_rewrites(name: &str) -> bool {
    ["NODE_OPTIONS", "NODE_PATH"]
        .iter()
        .any(
            |rewritten| {
                if cfg!(windows) {
                    name.eq_ignore_ascii_case(rewritten)
                } else {
                    name == *rewritten
                }
            },
        )
}

#[derive(Debug, Display, Error, Diagnostic)]
pub enum SideEffectsCacheKeyError {
    #[display(
        "sideEffectsCache.key.env lists {name:?}, whose value in an install script is set by pnpm"
    )]
    #[diagnostic(
        code(ERR_PNPM_SIDE_EFFECTS_CACHE_KEY_RESERVED_ENV),
        help(
            "Set a variable of your own to the value the build depends on, for example through `extraEnv` in an `updateConfig` hook, and list that variable instead."
        )
    )]
    ReservedEnvName { name: String },
}

#[cfg(test)]
mod tests;
