use crate::hash_object;
use serde_json::{
    Map,
    Value,
};

/// The `env=` segment of a side-effects cache key: a digest of each listed
/// environment variable's name and value.
///
/// - An unset variable (`None`) hashes differently from an empty one.
/// - The order of `variables` does not change the digest.
/// - The values are hashed, never stored, so they never reach a key.
#[must_use]
pub fn calc_env_hash<'a>(
    variables: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
) -> String {
    let entries: Map<String, Value> = variables
        .into_iter()
        .map(|(name, value)| {
            (name.to_owned(), value.map(str::to_owned).map_or(Value::Null, Value::String))
        })
        .collect();
    hash_object(&Value::Object(entries))
}

#[cfg(test)]
mod tests;
