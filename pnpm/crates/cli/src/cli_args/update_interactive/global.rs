use super::{
    PromptRow,
    PromptStyle,
    UpdatePrompt,
    report_cancelled,
    selected_packages,
};
use crate::cli_args::{
    global::has_pnpm_cli_dependency,
    outdated::{
        OutdatedQuery,
        TargetVersion,
        collect_outdated_for_importer,
        ignored_dependencies_matcher,
    },
    sanitize::sanitize_inline,
};
use miette::{
    WrapErr,
    miette,
};
use pnpm_config::Config;
use pnpm_package_manifest::DependencyGroup;
use pnpm_reporter::Reporter;
use std::{
    collections::HashSet,
    path::Path,
};

pub(crate) async fn select_global_package_groups<Reporter: self::Reporter>(
    base_config: &'static Config,
    packages: &[String],
    target_version: TargetVersion<'_>,
    prompt: UpdatePrompt,
) -> miette::Result<Option<HashSet<String>>> {
    let global_pkg_dir = base_config.global_pkg_dir
        .clone()
        .ok_or_else(|| {
            miette!(
                code = "ERR_PNPM_NO_GLOBAL_BIN_DIR",
                "Unable to find the global packages directory"
            )
        })?;
    let config = global_update_config(base_config);
    let ignored = ignored_dependencies_matcher(config);
    let query = global_outdated_query(target_version, ignored.as_ref());
    let Some(matched_packages) = matching_global_packages(&global_pkg_dir, packages)? else {
        return Ok(None);
    };
    let rows = outdated_group_rows(matched_packages, config, &query).await?;
    if rows.is_empty() {
        super::print_up_to_date(!matches!(target_version, TargetVersion::WithinRange));
        return Ok(None);
    }
    let Some(selected_indices) = prompt.select(
        "Choose which global package groups to update (space to select, enter to confirm)",
        &rows,
        (PromptStyle::GlobalGroups, &super::notes::ChoiceNotes::new()),
    )?
    else {
        report_cancelled::<Reporter>();
        return Ok(None);
    };
    let selected = selected_packages(&rows, &selected_indices).into_iter().collect::<HashSet<_>>();
    if selected.is_empty() {
        return Ok(None);
    }
    Ok(Some(selected))
}

fn global_outdated_query<'a>(
    target_version: TargetVersion<'a>,
    ignored: Option<&'a pnpm_matcher::Matcher>,
) -> OutdatedQuery<'a> {
    OutdatedQuery {
        target_version,
        include_direct: &[DependencyGroup::Prod],
        match_names: None,
        ignore_names: ignored,
        include_deprecated: false,
        full_metadata: false,
        apply_trust_policy: false,
        follow_prerelease_channels: false,
    }
}

/// One prompt row per global group that has an update available, labelled
/// with the packages the group would move.
async fn outdated_group_rows(
    matched_packages: Vec<pnpm_global::GlobalPackageInfo>,
    config: &'static Config,
    query: &OutdatedQuery<'_>,
) -> miette::Result<Vec<PromptRow>> {
    let mut rows = Vec::new();
    for pkg in matched_packages {
        let state = crate::state::State::init(pkg.install_dir.join("package.json"), config, false)
            .wrap_err("initialize global state")?;
        let lockfile = state.lockfile.get().wrap_err("load the lockfile")?;
        let mut outdated = collect_outdated_for_importer(
            &state.manifest,
            lockfile,
            pnpm_lockfile::Lockfile::ROOT_IMPORTER_KEY,
            config,
            &state.http_client,
            query,
        )
        .await?;
        // A global update never moves a package backwards, so a `--tag`
        // target below the installed version would be pinned back to it.
        outdated.retain(|package| package.target >= package.current);
        if outdated.is_empty() {
            continue;
        }
        let label = outdated
            .iter()
            .map(|package| {
                format!(
                    "{} {} → {}",
                    sanitize_inline(&package.alias),
                    package.current,
                    package.target,
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        rows.push(PromptRow::Choice {
            short: label.clone(),
            label,
            value: pkg.hash,
            notes_key: None,
        });
    }
    Ok(rows)
}

/// The global package groups the params select, or `None` after printing
/// why there is nothing to update. A global group is always updated as a
/// whole, so the params select groups rather than dependencies, the same
/// way `handle_global_update` reads them.
fn matching_global_packages(
    global_pkg_dir: &Path,
    packages: &[String],
) -> miette::Result<Option<Vec<pnpm_global::GlobalPackageInfo>>> {
    let global_packages = pnpm_global::scan_global_packages(global_pkg_dir)
        .map_err(|err| miette!("failed to scan global packages: {err}"))?;
    if global_packages.is_empty() {
        pnpm_diagnostics::println!("No global packages found");
        return Ok(None);
    }
    let global_packages: Vec<_> = global_packages
        .into_iter()
        .filter(|pkg| !has_pnpm_cli_dependency(pkg))
        .collect();
    if global_packages.is_empty() {
        pnpm_diagnostics::println!(
            r#"No global packages to update. Run "pnpm self-update" to update pnpm itself."#,
        );
        return Ok(None);
    }
    if packages.is_empty() {
        return Ok(Some(global_packages));
    }
    let matched = global_packages
        .into_iter()
        .filter(|pkg| {
            packages
                .iter()
                .any(|param| pkg.has_alias(param))
        })
        .collect::<Vec<_>>();
    if matched.is_empty() {
        pnpm_diagnostics::println!("No matching global packages found");
        return Ok(None);
    }
    Ok(Some(matched))
}

/// Global groups always write a lockfile; read it independently of the caller's
/// project lockfile setting when deciding which installed versions can update.
fn global_update_config(base_config: &Config) -> &'static Config {
    let mut config = base_config.clone();
    config.workspace_dir = None;
    config.shared_workspace_lockfile = false;
    config.configured_lockfile_dir = None;
    config.lockfile_dir = None;
    // A group's lockfile is written unconditionally (`run_group_install`
    // forces it) because it is where the installed versions are recorded, so
    // reading it back must not depend on the caller's `lockfile` setting.
    config.lockfile = true;
    Config::leak(config)
}
