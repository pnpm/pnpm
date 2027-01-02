//! The project selectors an `updateConfig` hook sets.

use miette::{
    IntoDiagnostic,
    Result,
    WrapErr,
};
use pnpm_config::Config;
use serde_json::Value;
use std::path::Path;

/// Apply the `filter` / `filterProd` selectors a hook set. Either one
/// replaces the `{.}...` default, which pnpm falls back to only when
/// nothing selected projects.
///
/// Relative directory selectors a hook sets are rebased from `base_dir` to
/// [`Config::dir`] so they select the same projects when `--dir` or the
/// working directory is not the workspace root.
pub(super) fn apply_project_selector_changes(
    config: &mut Config,
    delta: &Value,
    base_dir: &Path,
) -> Result<()> {
    let filter = hook_selectors(delta, "filter")?;
    let filter_prod = hook_selectors(delta, "filterProd")?;
    if filter.is_none() && filter_prod.is_none() {
        return Ok(());
    }
    let prev_filter = config.filter.clone();
    let prev_filter_prod = config.filter_prod.clone();
    let prefix = if config.dir.as_os_str().is_empty() { base_dir } else { &config.dir };
    let rebase = |selector: String| {
        pnpm_workspace_projects_filter::rebase_project_selector(&selector, base_dir, prefix)
    };
    if let Some(filter) = filter {
        config.filter = filter.into_iter().map(rebase).collect();
    } else if !config.cli_settings.contains("filter") {
        config.filter.clear();
    }
    if let Some(filter_prod) = filter_prod {
        config.filter_prod = filter_prod
            .into_iter()
            .map(rebase)
            .collect();
    }
    if config.filter != prev_filter || config.filter_prod != prev_filter_prod {
        config.filter_order.clear();
    }
    Ok(())
}

/// The selectors the hook output holds under `key`, if it set any.
fn hook_selectors(delta: &Value, key: &str) -> Result<Option<Vec<String>>> {
    delta
        .get(key)
        .filter(|value| !value.is_null())
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .into_diagnostic()
        .wrap_err_with(|| format!("the updateConfig hook produced an invalid {key} value"))
}
