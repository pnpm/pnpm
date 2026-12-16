//! Reading one setting from its lowercase or uppercase environment variable,
//! such as `pnpm_config_<setting>` or `PNPM_CONFIG_<SETTING>`.

use crate::api::EnvVar;
use pnpm_env_replace::pick_spelling;

/// Whether an empty variable counts as a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyEnvValue {
    /// An empty variable reads as unset.
    Unset,
    /// An empty variable is the value `""`.
    Value,
}

/// A setting's environment variable and its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigEnvVar {
    pub name: String,
    pub value: String,
}

/// Read `setting` (lower snake case, such as `store_dir`) from
/// `pnpm_config_<setting>` or `PNPM_CONFIG_<SETTING>`.
///
/// [`pick_spelling`] chooses between the two spellings.
#[must_use]
pub fn read_pnpm_config_env<Sys: EnvVar>(
    setting: &str,
    empty: EmptyEnvValue,
) -> Option<ConfigEnvVar> {
    read_config_env::<Sys>("pnpm_config_", setting, empty)
}

/// [`read_pnpm_config_env`] for another lowercase variable prefix, such as
/// `npm_config_`.
pub(crate) fn read_config_env<Sys: EnvVar>(
    prefix: &str,
    setting: &str,
    empty: EmptyEnvValue,
) -> Option<ConfigEnvVar> {
    let lower = format!("{prefix}{setting}");
    let upper = lower.to_ascii_uppercase();
    let read = |name: &str| {
        Sys::var(name).filter(|value| empty == EmptyEnvValue::Value || !value.is_empty())
    };
    let values = [read(&lower), read(&upper)];
    let env_names = || Sys::vars().into_iter().map(|(name, _)| name);
    let (name, value) = pick_spelling([lower.as_str(), upper.as_str()], values, env_names)?;
    Some(ConfigEnvVar { name: name.to_owned(), value })
}

#[cfg(test)]
mod tests;
