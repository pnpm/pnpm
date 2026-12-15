//! Choosing between two spellings of one environment variable, such as
//! `pnpm_config_registry` and `PNPM_CONFIG_REGISTRY`.

use std::ffi::OsStr;

/// The spelling the environment applies when a setting has two.
///
/// `values` holds the value of each spelling in `spellings`, `None` for one
/// that is unset. When both are set to different values, the spelling that
/// comes later in `env_names`, the variable names in environment order, wins,
/// as in npm and the TypeScript pnpm. Neither spelling outranks the other.
/// `env_names` is only called in that case. If it lists neither spelling, the
/// first one wins.
pub fn pick_spelling<Value, EnvName, EnvNames>(
    spellings: [&str; 2],
    values: [Option<Value>; 2],
    env_names: impl FnOnce() -> EnvNames,
) -> Option<(&str, Value)>
where
    Value: PartialEq,
    EnvName: AsRef<OsStr>,
    EnvNames: IntoIterator<Item = EnvName>,
{
    let [first_spelling, second_spelling] = spellings;
    match values {
        [Some(first), Some(second)] if first != second => {
            let later = env_names()
                .into_iter()
                .filter_map(|name| {
                    spellings
                        .into_iter()
                        .find(|spelling| OsStr::new(spelling) == name.as_ref())
                })
                .last();
            Some(if later == Some(second_spelling) {
                (second_spelling, second)
            } else {
                (first_spelling, first)
            })
        }
        [Some(first), _] => Some((first_spelling, first)),
        [None, second] => second.map(|second| (second_spelling, second)),
    }
}

#[cfg(test)]
mod tests;
