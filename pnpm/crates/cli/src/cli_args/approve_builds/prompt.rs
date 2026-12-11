#[cfg(not(target_family = "wasm"))]
use dialoguer::{
    Confirm,
    MultiSelect,
};
#[cfg(not(target_family = "wasm"))]
use miette::IntoDiagnostic;
use pnpm_package_manager::short_package_label;
use std::collections::{
    BTreeMap,
    BTreeSet,
};

/// Given package keys, format each into a short label, appending
/// `[{key}]` if the short label collides with another key's. A key given
/// twice is one key.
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
    items
        .into_iter()
        .map(|key| {
            let base = short_package_label(key);
            let label = if counts.get(&base).copied().unwrap_or(0) > 1 {
                format!("{base} [{key}]")
            } else {
                base
            };
            (key, label)
        })
        .collect()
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
