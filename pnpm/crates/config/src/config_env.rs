//! Reading one setting from its lowercase or uppercase environment variable,
//! such as `pnpm_config_<setting>` or `PNPM_CONFIG_<SETTING>`.

use crate::api::EnvVar;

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
/// When both spellings are set, the variable that comes later in the process
/// environment wins, as in npm and the TypeScript pnpm. Neither spelling
/// outranks the other.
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
    let read = |name: String| {
        let value =
            Sys::var(&name).filter(|value| empty == EmptyEnvValue::Value || !value.is_empty())?;
        Some(ConfigEnvVar { name, value })
    };
    let lower = read(format!("{prefix}{setting}"));
    let upper = read(format!("{prefix}{setting}").to_ascii_uppercase());
    match (lower, upper) {
        (Some(lower), Some(upper)) if lower.value != upper.value => {
            Some(if is_later_in_env::<Sys>(&upper.name, &lower.name) { upper } else { lower })
        }
        (lower, upper) => lower.or(upper),
    }
}

/// Whether `name` comes after `other` in [`EnvVar::vars`].
///
/// An [`EnvVar`] that lists no variables cannot order them, so `other` wins.
fn is_later_in_env<Sys: EnvVar>(name: &str, other: &str) -> bool {
    Sys::vars()
        .iter()
        .rev()
        .find_map(|(var, _)| {
            if var == name {
                Some(true)
            } else if var == other {
                Some(false)
            } else {
                None
            }
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests;
