#[cfg(not(target_family = "wasm"))]
use dialoguer::{
    Confirm,
    MultiSelect,
};
#[cfg(not(target_family = "wasm"))]
use miette::IntoDiagnostic;
use pnpm_network::redact_specifier_for_display;
use pnpm_package_manager::short_package_label;
use pnpm_package_name::parse_dep_path_name_version;
use std::collections::{
    BTreeMap,
    BTreeSet,
};

/// Given package keys, format each into a short label, appending
/// `[{key}]` if the short label collides with another key's. A key that
/// [`is_printable_selector`] rejects gets its [`hidden_selector`] instead.
/// Labels still equal after that get `(1)`, `(2)`, ... in key order. A key
/// given twice is one key.
pub(crate) fn disambiguated_labels<'a>(
    keys: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<&'a str, String> {
    let items: BTreeSet<&'a str> = keys.into_iter().collect();
    let mut counts = BTreeMap::<String, usize>::new();
    for &key in &items {
        *counts
            .entry(short_package_label(key))
            .or_default() += 1;
    }
    let mut labels = items
        .into_iter()
        .map(|key| {
            let base = short_package_label(key);
            if counts.get(&base).copied().unwrap_or(0) <= 1 {
                return (key, base);
            }
            if is_printable_selector(key) {
                return (key, format!("{base} [{key}]"));
            }
            (key, format!("{base} {}", hidden_selector(key)))
        })
        .collect();
    number_equal_labels(&mut labels);
    labels
}

/// Append `(1)`, `(2)`, ... to labels shared by several keys, which happens
/// only when hidden selectors differ in nothing but their secrets.
fn number_equal_labels(labels: &mut BTreeMap<&str, String>) {
    let mut counts = BTreeMap::<String, usize>::new();
    for label in labels.values() {
        *counts.entry(label.clone()).or_default() += 1;
    }
    let mut seen = BTreeMap::<String, usize>::new();
    for label in labels.values_mut() {
        if counts
            .get(label.as_str())
            .copied()
            .unwrap_or(0)
            <= 1
        {
            continue;
        }
        let position = seen.entry(label.clone()).or_default();
        *position += 1;
        *label = format!("{label} ({position})");
    }
}

/// Whether `key` can be printed: it has no query, which can hold a token in
/// any URL scheme, and display redaction leaves its source unchanged.
pub(crate) fn is_printable_selector(key: &str) -> bool {
    let source = source_of(key);
    !source.contains('?') && redact_specifier_for_display(source) == source
}

/// What stands in for a key that cannot be printed: its source without
/// credentials and query.
pub(crate) fn hidden_selector(key: &str) -> String {
    let source = source_of(key);
    let without_query = source.split_once('?').map_or(source, |(before, _)| before);
    format!("[selector hidden: {}]", redact_specifier_for_display(without_query))
}

/// The part of `key` after the package name, or the whole key when it has
/// no version.
fn source_of(key: &str) -> &str {
    parse_dep_path_name_version(key)
        .and_then(|(name, _)| key.get(name.len() + 1..))
        .unwrap_or(key)
}

/// Show a checkbox prompt over `choices` (value, label) and return the
/// chosen values, or `None` when the prompt is interrupted.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn prompt_for_choices(
    prompt: &str,
    choices: &[(String, String)],
) -> miette::Result<Option<Vec<String>>> {
    let labels: Vec<&str> = choices
        .iter()
        .map(|(_, label)| label.as_str())
        .collect();
    match MultiSelect::new()
        .with_prompt(format!("{prompt} (<space> to select, <enter> to confirm)"))
        .items(&labels)
        .interact_opt()
        .into_diagnostic()?
    {
        Some(indices) => Ok(Some(
            indices
                .into_iter()
                .map(|index| choices[index].0.clone())
                .collect(),
        )),
        None => Ok(None),
    }
}

/// Ask a yes/no question that defaults to "no", matching pnpm's
/// `confirm({ default: false })`.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn confirm(message: &str) -> miette::Result<bool> {
    Confirm::new()
        .with_prompt(message)
        .default(false)
        .interact()
        .into_diagnostic()
}
