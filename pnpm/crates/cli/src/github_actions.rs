use pnpm_config::Config;
use pnpm_github_actions::ReleaseAge;
use pnpm_matcher::Matcher;
use pnpm_package_manager::PickPolicy;

/// GitHub Actions dependencies are opt-in. Reading them means running `git
/// ls-remote` against every referenced repository, so `pnpm outdated` and
/// `pnpm update` only look at workflow files when asked to, either with
/// `--include-github-actions` or with `update.githubActions: true`.
pub(crate) fn opted_in(include_github_actions: bool, config: &Config) -> bool {
    include_github_actions || config.update_config.github_actions.unwrap_or(false)
}

/// The actions `selectors` pick, less those `update.ignoreDeps` holds back.
/// [`None`] picks every action.
pub(crate) fn action_matcher(selectors: &[String], config: &Config) -> Option<Matcher> {
    let selected = pnpm_github_actions::selector_matcher(selectors);
    let Some(ignored) = ignored_actions_matcher(config) else {
        return selected;
    };
    let selected = selected.unwrap_or_else(|| pnpm_matcher::create_matcher(&["*".to_string()]));
    Some(selected.except(ignored))
}

/// The `update.ignoreDeps` patterns shaped like `owner/repo`. A package
/// pattern such as `react*` would otherwise also match an action name.
fn ignored_actions_matcher(config: &Config) -> Option<Matcher> {
    let patterns = config.update_config.ignore_dependencies
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|pattern| pnpm_github_actions::is_selector(pattern))
        .cloned()
        .collect::<Vec<_>>();
    if !pnpm_matcher::has_include_pattern(&patterns) {
        return None;
    }
    pnpm_github_actions::selector_matcher(&patterns)
}

pub(crate) fn without_action_selectors(selectors: &[String]) -> Vec<String> {
    let package_selectors = selectors
        .iter()
        .filter(|selector| !pnpm_github_actions::is_selector(selector))
        .cloned()
        .collect();
    pnpm_matcher::prune_orphan_ignores(package_selectors, selectors)
}

pub(crate) fn selects_actions_only(selectors: &[String], package_selectors: &[String]) -> bool {
    package_selectors.is_empty()
        && selectors
            .iter()
            .any(|selector| {
                !selector.starts_with('!') && pnpm_github_actions::is_selector(selector)
            })
}

/// The `minimumReleaseAge` policy GitHub Actions versions are held to: the
/// one registry packages are, with `minimumReleaseAgeExclude` matched against
/// the action and repository names.
pub(crate) fn release_age(config: &Config) -> miette::Result<Option<ReleaseAge>> {
    let policy = PickPolicy::from_config(config).map_err(miette::Report::new)?;
    Ok(policy.published_by.map(|published_by| ReleaseAge {
        published_by,
        exclude: policy.published_by_exclude,
    }))
}

#[cfg(test)]
mod tests;
