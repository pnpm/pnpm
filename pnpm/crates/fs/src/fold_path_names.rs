use icu_normalizer::DecomposingNormalizerBorrowed;

/// `path` in a form that is equal for spellings a case- and
/// normalization-insensitive filesystem such as APFS resolves to one entry.
///
/// Compare the result only with another folded path. Some filesystems keep
/// names with equal folded forms apart.
#[must_use]
pub fn fold_path_names(path: &str) -> String {
    if path.is_ascii() {
        return path.to_ascii_lowercase();
    }
    // Lowercase alone keeps letters apart that share only their uppercase
    // form, such as `ς` and `σ`. Uppercase alone keeps `ẞ` and `ß` apart.
    DecomposingNormalizerBorrowed::new_nfd()
        .normalize(path)
        .chars()
        .flat_map(char::to_lowercase)
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests;
