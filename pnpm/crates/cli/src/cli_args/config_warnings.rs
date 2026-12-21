//! The stderr channel for config-load warnings.
//!
//! pnpm collects the warnings raised while reading config and prints them
//! with `console.warn` (to stderr, outside the reporter, on every command
//! and under every reporter) so they never mix into the stdout a script
//! captures. Warnings emitted through the reporter stay on stdout; only
//! config-load warnings and the project checks that run before the command
//! belong here.

pub(crate) use load_report::ConfigWarnings;

mod load_report;

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::{
    Config,
    NodeLinker,
    ProjectConfig,
    UnrecognizedSettings,
    WorkspaceKeyIssues,
    known_settings::{
        annotate_unknown_setting,
        deprecated_setting_advice,
    },
    naming_cases::to_camel_case,
    refused_keys::where_refused_key_belongs,
};
use pnpm_default_reporter::colors::Colors;
use pnpm_network::redact_and_sanitize;
use pnpm_resolving_npm_resolver::BUILTIN_REGISTRIES_BY_PREFIX;
use std::{
    collections::BTreeSet,
    fmt::Write as _,
    io::{
        IsTerminal,
        Write,
    },
};

/// Write a `[WARN]`-labelled config-load warning to stderr. Best-effort:
/// a warning must never abort the command, so a failed write (a closed
/// stderr, a consumer that exited) is discarded, as the reporter sinks
/// discard theirs.
pub(crate) fn emit_config_warning(message: &str) {
    // Styling is keyed off stdout, not stderr: pnpm's `formatWarn` colors
    // with chalk's default (stdout-probing) instance even though
    // `console.warn` writes to stderr.
    let colors =
        Colors { enabled: pnpm_default_reporter::colors_enabled(std::io::stdout().is_terminal()) };
    let _ = writeln!(std::io::stderr(), "{} {message}", colors.warn_label());
}

/// Warn about `registries` entries that name no configured registry.
///
/// Such an entry is inert (the wrong URL, a stale entry, a scope that moved)
/// and silently doing nothing is the failure mode users cannot debug. A warning
/// rather than an error: a shared config dependency can legitimately describe
/// registries a given project does not use.
pub(crate) fn warn_unmatched_registry_options(config: &Config) {
    if let Some(message) = unmatched_registry_options_warning(config) {
        emit_config_warning(&message);
    }
}

/// The message [`warn_unmatched_registry_options`] emits, or [`None`] when
/// every entry matches. Split out so the wording is testable without
/// capturing stderr.
fn unmatched_registry_options_warning(config: &Config) -> Option<String> {
    if config.registry_options_by_url.is_empty() {
        return None;
    }
    let registries_by_scope = config.resolved_registries();
    let configured: BTreeSet<&str> = registries_by_scope
        .values()
        .chain(config.registries_by_prefix.values())
        .map(String::as_str)
        .chain(BUILTIN_REGISTRIES_BY_PREFIX.iter().map(|(_, url)| *url))
        .collect();
    let unmatched = config.registry_options_by_url
        .keys()
        .filter(|registry| !configured.contains(registry.as_str()))
        .map(|registry| format!(r#""{}""#, redact_and_sanitize(registry)))
        .collect::<Vec<_>>();
    if unmatched.is_empty() {
        return None;
    }
    // A registry URL can carry `user:pass@` credentials, so neither list may be
    // echoed raw into a terminal or a CI log.
    let configured = configured
        .iter()
        .map(|registry| format!(r#""{}""#, redact_and_sanitize(registry)))
        .collect::<Vec<_>>()
        .join(", ");
    Some(format!(
        r#"The following "registries" entries do not match any configured registry and were ignored: {}. The configured registries are: {configured}."#,
        unmatched.join(", "),
    ))
}

/// Warn about `packageConfigs` entries the run cannot apply.
///
/// A per-project setting reaches its project through the install that
/// project owns. A workspace that shares one lockfile runs no such
/// install (it resolves and writes every project together) so the
/// entries are inert there, and silently keeping the workspace-wide
/// value is the failure mode users cannot debug.
pub(crate) fn warn_unapplied_package_configs(config: &Config) {
    if let Some(message) = unapplied_package_configs_warning(config) {
        emit_config_warning(&message);
    }
}

/// The message [`warn_unapplied_package_configs`] emits, or [`None`] when
/// every entry applies. Split out so the wording is testable without
/// capturing stderr.
fn unapplied_package_configs_warning(config: &Config) -> Option<String> {
    if !config.shares_one_lockfile() {
        return None;
    }
    let ignored = config.package_configs
        .iter()
        .flatten()
        .flat_map(|(project, settings)| {
            let ProjectConfig {
                hoist,
                modules_dir,
                overrides,
                save_exact,
                save_prefix,
            } = settings;
            [
                hoist.is_some().then_some("hoist"),
                modules_dir.is_some().then_some("modulesDir"),
                overrides.is_some().then_some("overrides"),
                save_exact.is_some().then_some("saveExact"),
                save_prefix.is_some().then_some("savePrefix"),
            ]
            .into_iter()
            .flatten()
            .map(move |setting| format!(r#""{}.{setting}""#, redact_and_sanitize(project)))
        })
        .collect::<Vec<_>>();
    if ignored.is_empty() {
        return None;
    }
    Some(format!(
        r#"The following "packageConfigs" settings were ignored: {}. They apply only when each project has its own lockfile ("sharedWorkspaceLockfile: false")."#,
        ignored.join(", "),
    ))
}

/// Settings in a project's `pnpm-workspace.yaml` that this version of pnpm
/// does not recognize, raised instead of a warning when the project pins a
/// pnpm the running pnpm satisfies: with the pin honored, the keys cannot be
/// meant for a different pnpm version, so they are a typo or a removed
/// setting the project must fix.
#[derive(Debug, Display, Error, Diagnostic)]
#[display(
    "The following settings in pnpm-workspace.yaml are not recognized by this version of pnpm: {keys}."
)]
#[diagnostic(
    code(ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS),
    help(
        "The project pins pnpm to a version the running pnpm satisfies, so these settings cannot be meant for a different pnpm version. Remove them from pnpm-workspace.yaml or fix their spelling."
    )
)]
pub(crate) struct UnrecognizedWorkspaceSettingsError {
    keys: String,
}

/// The `tasks` section's counterpart to
/// [`UnrecognizedWorkspaceSettingsError`], raised under the same condition
/// and for the same reason.
#[derive(Debug, Display, Error, Diagnostic)]
#[display(
    "The following task settings in pnpm-workspace.yaml are not recognized by this version of pnpm: {settings}."
)]
#[diagnostic(
    code(ERR_PNPM_UNRECOGNIZED_WORKSPACE_SETTINGS),
    help(
        r#"The project pins pnpm to a version the running pnpm satisfies, so these settings cannot be meant for a different pnpm version. A task declares "concurrency", "concurrencyGroup", "priority", "dependsOn", "outputs", "inputs", "env", "cache", or "cargoTargetDir"."#
    )
)]
pub(crate) struct UnrecognizedTaskSettingsError {
    settings: String,
}

/// Report the problem keys of the project's `pnpm-workspace.yaml`, in pnpm's
/// order (refused, unrecognized, kebab-case), then the deprecated ones.
/// Unrecognized keys are a warning, or (when `strict` (the running pnpm is
/// the version the project pins)) the errors above, raised after the other
/// warnings are out.
pub(crate) fn report_workspace_key_issues(
    issues: &WorkspaceKeyIssues,
    linker: NodeLinker,
    strict: bool,
) -> miette::Result<()> {
    if !issues.refused.is_empty() {
        emit_config_warning(&refused_workspace_keys_warning(&issues.refused));
    }
    let unrecognized = annotate_unknown_settings(&issues.unrecognized);
    let task_settings = render_unrecognized_settings(&issues.unrecognized_task_settings);
    if !strict && let Some(unrecognized) = unrecognized.as_deref() {
        emit_config_warning(&format!(
            "The following settings in pnpm-workspace.yaml are not recognized by this version of pnpm and were ignored: {unrecognized}.",
        ));
    }
    // Under `strict` an unrecognized top-level key is raised below and
    // preempts the task settings, which would otherwise go unreported until
    // the run after the one that fixed it.
    if let Some(task_settings) = task_settings.as_deref()
        && (!strict || unrecognized.is_some())
    {
        emit_config_warning(&format!(
            "The following task settings in pnpm-workspace.yaml are not recognized by this version of pnpm and were ignored: {task_settings}.",
        ));
    }
    warn_unrecognized_permissions(&issues.unrecognized_permissions);
    warn_spelling_and_deprecation_issues(issues, linker);
    if !strict {
        return Ok(());
    }
    if let Some(keys) = unrecognized {
        return Err(UnrecognizedWorkspaceSettingsError { keys }.into());
    }
    if let Some(settings) = task_settings {
        return Err(UnrecognizedTaskSettingsError { settings }.into());
    }
    Ok(())
}

/// Whether [`report_workspace_key_issues`] fails under `strict`.
pub(crate) fn key_issues_fail_when_strict(issues: &WorkspaceKeyIssues) -> bool {
    !issues.unrecognized.is_empty() || issues.unrecognized_task_settings.total > 0
}

/// Warn about kebab-case spellings of known settings and about deprecated
/// settings. Neither fails the command under `strict`.
fn warn_spelling_and_deprecation_issues(issues: &WorkspaceKeyIssues, linker: NodeLinker) {
    if !issues.non_camel_case.is_empty() {
        emit_config_warning(&non_camel_case_workspace_keys_warning(&issues.non_camel_case));
    }
    if !issues.deprecated.is_empty() {
        emit_config_warning(&deprecated_workspace_keys_warning(&issues.deprecated, linker));
    }
}

fn warn_unrecognized_permissions(permissions: &UnrecognizedSettings) {
    let Some(paths) = render_unrecognized_settings(permissions) else { return };
    emit_config_warning(&format!(
        "The following permissions in pnpm-workspace.yaml are not recognized by this version of pnpm and were ignored: {paths}.",
    ));
}

fn refused_workspace_keys_warning(keys: &[String]) -> String {
    let keys = keys
        .iter()
        .map(|key| redact_and_sanitize(key))
        .map(|key| format!(r#""{key}" ({})"#, where_refused_key_belongs(&to_camel_case(&key))))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "The following settings cannot be set in a project's pnpm-workspace.yaml and were ignored: {keys}.",
    )
}

fn annotate_unknown_settings(keys: &[String]) -> Option<String> {
    if keys.is_empty() {
        return None;
    }
    Some(
        keys.iter()
            .map(|key| annotate_unknown_setting(&redact_and_sanitize(key)))
            .collect::<Vec<_>>()
            .join(", "),
    )
}

fn render_unrecognized_settings(settings: &UnrecognizedSettings) -> Option<String> {
    if settings.total == 0 {
        return None;
    }
    let mut rendered = settings.named
        .iter()
        .map(|setting| format!(r#""{}""#, redact_and_sanitize(setting)))
        .collect::<Vec<_>>()
        .join(", ");
    let unnamed = settings.total - settings.named.len();
    if unnamed > 0 {
        let _ = write!(rendered, ", and {unnamed} more");
    }
    Some(rendered)
}

fn non_camel_case_workspace_keys_warning(keys: &[String]) -> String {
    let keys = keys
        .iter()
        .map(|key| redact_and_sanitize(key))
        .map(|key| format!(r#""{key}" (use "{}")"#, to_camel_case(&key)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "The following settings in pnpm-workspace.yaml were ignored because they are not written in camelCase: {keys}.",
    )
}

fn deprecated_workspace_keys_warning(keys: &[String], linker: NodeLinker) -> String {
    let keys = keys
        .iter()
        .filter_map(|key| {
            let (supported, advice) = deprecated_setting_advice(key)?;
            let action = if linker == supported {
                advice
            } else {
                "remove it if you only use the current linker"
            };
            Some(format!(r#""{key}" ({action})"#))
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("The following settings in pnpm-workspace.yaml are deprecated: {keys}.")
}

pub(crate) fn warn_shared_workspace_lockfile_outside_workspace(
    shared_workspace_lockfile_cli: Option<bool>,
    workspace_dir: Option<&std::path::Path>,
) {
    if let Some(message) = shared_workspace_lockfile_outside_workspace_warning(
        shared_workspace_lockfile_cli,
        workspace_dir,
    ) {
        emit_config_warning(&message);
    }
}

pub(super) fn shared_workspace_lockfile_outside_workspace_warning(
    shared_workspace_lockfile_cli: Option<bool>,
    workspace_dir: Option<&std::path::Path>,
) -> Option<String> {
    (shared_workspace_lockfile_cli.is_some() && workspace_dir.is_none()).then(|| {
        r#"The "shared-workspace-lockfile" option was ignored because no "pnpm-workspace.yaml" was found."#
            .to_string()
    })
}

#[cfg(test)]
mod tests;
