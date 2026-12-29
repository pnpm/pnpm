use std::{
    io::Write,
    marker::PhantomData,
    path::Path,
};

use derive_more::{
    Display,
    Error,
};
use miette::Diagnostic;
use pnpm_config::{
    Config,
    version_policy::{
        VersionPolicyError,
        merge_package_version_specs,
    },
};
use pnpm_reporter::{
    LogEvent,
    LogLevel,
    PnpmLog,
    PromptAction,
    PromptLog,
    Reporter,
};
use pnpm_resolving_resolver_base::ResolutionPolicyViolation;
use pnpm_workspace_manifest_writer::{
    UpdateWorkspaceManifestError,
    UpdateWorkspaceManifestOptions,
    update_workspace_manifest_with_pruned_exclusions,
};

use pnpm_resolving_npm_resolver::MINIMUM_RELEASE_AGE_VIOLATION_CODE;

#[derive(Debug, Display, Error, Diagnostic)]
pub enum MinimumReleaseAgeError {
    #[display(
        "minimumReleaseAgeStrict cannot be combined with --no-save: approval would require writing to minimumReleaseAgeExclude in pnpm-workspace.yaml, which --no-save prevents.\n{violations}"
    )]
    #[diagnostic(
        code(ERR_PNPM_STRICT_MIN_RELEASE_AGE_REQUIRES_SAVE),
        help(
            "Drop --no-save so the exclude list can be persisted, add these picks to minimumReleaseAgeExclude, or set minimumReleaseAgeStrict: false."
        )
    )]
    StrictRequiresSave { violations: String },

    #[diagnostic(
        code(ERR_PNPM_NO_MATURE_MATCHING_VERSION),
        help(
            "Run the install interactively to approve these picks, add them to minimumReleaseAgeExclude in pnpm-workspace.yaml, or wait for the packages to mature (move referenceTime forward if it is set)."
        )
    )]
    NoMatureMatchingVersion { message: String },

    #[display("Aborted: the immature versions were not approved.")]
    #[diagnostic(
        code(ERR_PNPM_MINIMUM_RELEASE_AGE_DENIED),
        help(
            "Re-run without minimumReleaseAgeStrict: true, or wait for the packages to mature past the configured cutoff (move referenceTime forward if it is set)."
        )
    )]
    Denied,

    #[display("Failed to read minimumReleaseAge approval: {_0}")]
    #[diagnostic(code(ERR_PNPM_PACKAGE_MANAGER_MINIMUM_RELEASE_AGE_PROMPT))]
    Prompt(#[error(source)] dialoguer::Error),

    #[diagnostic(transparent)]
    VersionPolicy(#[error(source)] VersionPolicyError),

    #[diagnostic(transparent)]
    WriteWorkspaceManifest(#[error(source)] UpdateWorkspaceManifestError),
}

/// What a run may do with the resolution-policy bypasses an immature pick
/// needs, such as the `minimumReleaseAgeExclude` entries approving one
/// appends to `pnpm-workspace.yaml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyExcludes {
    /// Append them to the workspace manifest: `install`, `add`, `dedupe`,
    /// and `update` without `--no-save`.
    Persist,
    /// Leave the workspace manifest alone. An approval given at the prompt
    /// covers this run only: `dedupe --check`, `remove`, `--dry-run`, and
    /// embedder-driven installs.
    Skip,
    /// Leave the workspace manifest alone because the user asked for no
    /// manifest writes (`update --no-save`), and refuse a run that needs an
    /// approval it could not record there.
    Forbidden,
}

impl PolicyExcludes {
    /// What a run that writes nothing may still do: a would-be write
    /// becomes a skip, a refusal stays a refusal.
    pub(crate) fn without_writes(self) -> Self {
        match self {
            Self::Persist | Self::Skip => Self::Skip,
            Self::Forbidden => Self::Forbidden,
        }
    }
}

pub(crate) async fn handle_minimum_release_age_violations<ReporterImpl: Reporter>(
    config: &Config,
    workspace_dir: &Path,
    violations: &[ResolutionPolicyViolation],
    can_prompt: bool,
    policy_excludes: PolicyExcludes,
) -> Result<(), MinimumReleaseAgeError> {
    handle_minimum_release_age_violations_with::<ReporterImpl, _>(
        config,
        workspace_dir,
        violations,
        can_prompt,
        policy_excludes,
        &mut DialoguerPrompt,
    )
    .await
}

pub(crate) async fn confirm_install<ReporterImpl: Reporter>(
    message: &str,
) -> dialoguer::Result<bool> {
    DialoguerPrompt.confirm(message, PromptGuard::<ReporterImpl>::acquire().await).await
}

trait ApprovalPrompt {
    async fn confirm(
        &mut self,
        message: &str,
        guard: PromptGuard<impl Reporter>,
    ) -> dialoguer::Result<bool>;
}

struct DialoguerPrompt;

impl ApprovalPrompt for DialoguerPrompt {
    async fn confirm(
        &mut self,
        message: &str,
        guard: PromptGuard<impl Reporter>,
    ) -> dialoguer::Result<bool> {
        let message = message.to_owned();
        tokio::task::spawn_blocking(move || {
            // The blocking read can outlive a cancelled workspace task.
            let _guard = guard;
            let (list, question) =
                message.rsplit_once('\n').expect("approval question follows the version list");
            // Dialoguer only clears the last line when it renders the answer.
            writeln!(std::io::stderr(), "{list}")?;
            #[cfg(not(target_family = "wasm"))]
            let result = dialoguer::Confirm::new()
                .with_prompt(question)
                .default(false)
                .interact();
            #[cfg(target_family = "wasm")]
            let result =
                pnpm_wasm_host::confirm(question, Some(false)).map_err(dialoguer::Error::IO);
            result
        })
        .await
        .map_err(std::io::Error::other)
        .map_err(dialoguer::Error::IO)?
    }
}

async fn handle_minimum_release_age_violations_with<ReporterImpl, Prompt>(
    config: &Config,
    workspace_dir: &Path,
    violations: &[ResolutionPolicyViolation],
    can_prompt: bool,
    policy_excludes: PolicyExcludes,
    prompt: &mut Prompt,
) -> Result<(), MinimumReleaseAgeError>
where
    ReporterImpl: Reporter,
    Prompt: ApprovalPrompt,
{
    let workspace_dir = config.target_workspace_dir.as_deref().unwrap_or(workspace_dir);
    let strict = config.resolved_minimum_release_age_strict();
    if !strict && policy_excludes != PolicyExcludes::Persist {
        return Ok(());
    }
    let immature = sorted_immature_violations(violations);
    if immature.is_empty() {
        return Ok(());
    }

    if !strict {
        return persist_and_report_excludes::<ReporterImpl>(
            workspace_dir,
            &immature,
            ExcludeReportMode::Loose,
        );
    }

    if policy_excludes == PolicyExcludes::Forbidden {
        let violations = format_violation_error(&immature);
        return Err(MinimumReleaseAgeError::StrictRequiresSave { violations });
    }

    if !can_prompt {
        let message = format_violation_error(&immature);
        return Err(MinimumReleaseAgeError::NoMatureMatchingVersion { message });
    }

    let message = format_prompt(&immature);
    let confirmed = prompt
        .confirm(&message, PromptGuard::<ReporterImpl>::acquire().await)
        .await
        .map_err(MinimumReleaseAgeError::Prompt)?;
    if !confirmed {
        return Err(MinimumReleaseAgeError::Denied);
    }

    if policy_excludes != PolicyExcludes::Persist {
        return Ok(());
    }
    persist_and_report_excludes::<ReporterImpl>(
        workspace_dir,
        &immature,
        ExcludeReportMode::ApprovedAtPrompt,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExcludeReportMode {
    Loose,
    ApprovedAtPrompt,
}

fn persist_and_report_excludes<ReporterImpl: Reporter>(
    workspace_dir: &Path,
    immature: &[&ResolutionPolicyViolation],
    mode: ExcludeReportMode,
) -> Result<(), MinimumReleaseAgeError> {
    let added: Vec<String> = immature
        .iter()
        .map(|violation| format!("{}@{}", violation.name, violation.version))
        .collect();
    let added = merge_package_version_specs(&added).map_err(MinimumReleaseAgeError::VersionPolicy)?;
    write_and_report_excludes::<ReporterImpl>(workspace_dir, &added, mode)
}

/// Add release-age fallback picks that a loose resolution made to
/// `minimumReleaseAgeExclude` and report them. `picks` are already merged
/// `name@version || version` specs.
pub fn persist_loose_release_age_picks<ReporterImpl: Reporter>(
    workspace_dir: &Path,
    picks: &[String],
) -> Result<(), MinimumReleaseAgeError> {
    write_and_report_excludes::<ReporterImpl>(workspace_dir, picks, ExcludeReportMode::Loose)
}

fn write_and_report_excludes<ReporterImpl: Reporter>(
    workspace_dir: &Path,
    added: &[String],
    mode: ExcludeReportMode,
) -> Result<(), MinimumReleaseAgeError> {
    let edits = update_workspace_manifest_with_pruned_exclusions(
        workspace_dir,
        &UpdateWorkspaceManifestOptions {
            added_minimum_release_age_excludes: added,
            ..Default::default()
        },
    )
    .map_err(MinimumReleaseAgeError::WriteWorkspaceManifest)?;

    let count = added.len();
    let entry_word = if count == 1 { "entry" } else { "entries" };
    let mut level = LogLevel::Info;
    let message = match mode {
        ExcludeReportMode::Loose if edits.added_to_age_policy => {
            level = LogLevel::Warn;
            format!(
                "Added {count} {entry_word} to agePolicy.exclude in the workspace configuration because no matching release was old enough.\n  {}",
                added.join("\n  "),
            )
        }
        ExcludeReportMode::ApprovedAtPrompt if edits.added_to_age_policy => {
            format!(
                "Added {count} {entry_word} to agePolicy.exclude in the workspace configuration (approved at the prompt)",
            )
        }
        ExcludeReportMode::Loose => format!(
            "Added {count} {entry_word} to minimumReleaseAgeExclude in pnpm-workspace.yaml (set minimumReleaseAgeStrict to true to gate these updates with a prompt):\n  {}",
            added.join("\n  "),
        ),
        ExcludeReportMode::ApprovedAtPrompt => format!(
            "Added {count} {entry_word} to minimumReleaseAgeExclude in pnpm-workspace.yaml (approved at the prompt)",
        ),
    };

    ReporterImpl::emit(&LogEvent::Pnpm(PnpmLog {
        level,
        message,
        prefix: workspace_dir.to_string_lossy().into_owned(),
    }));
    Ok(())
}

fn sorted_immature_violations(
    violations: &[ResolutionPolicyViolation],
) -> Vec<&ResolutionPolicyViolation> {
    let mut immature: Vec<_> = violations
        .iter()
        .filter(|violation| violation.code == MINIMUM_RELEASE_AGE_VIOLATION_CODE)
        .collect();
    immature.sort_by_cached_key(|violation| format!("{}@{}", violation.name, violation.version));
    immature.dedup_by(|left, right| left.name == right.name && left.version == right.version);
    immature
}

fn format_violation_error(violations: &[&ResolutionPolicyViolation]) -> String {
    format!(
        "{} {} not meet the minimumReleaseAge constraint:\n{}",
        violations.len(),
        if violations.len() == 1 { "version does" } else { "versions do" },
        violations
            .iter()
            .map(|violation| format!(
                "  {}@{} {}",
                violation.name, violation.version, violation.reason
            ))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn format_prompt(violations: &[&ResolutionPolicyViolation]) -> String {
    format!(
        "{} {} not meet the minimumReleaseAge constraint:\n{}\nAdd to minimumReleaseAgeExclude in pnpm-workspace.yaml and proceed with the install?",
        violations.len(),
        if violations.len() == 1 { "version does" } else { "versions do" },
        violations
            .iter()
            .map(|violation| format!("  {}@{}", violation.name, violation.version))
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

struct PromptGuard<ReporterImpl: Reporter> {
    _terminal: tokio::sync::MutexGuard<'static, ()>,
    _reporter: PhantomData<ReporterImpl>,
}

impl<ReporterImpl: Reporter> PromptGuard<ReporterImpl> {
    async fn acquire() -> Self {
        static TERMINAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let terminal = TERMINAL.lock().await;
        ReporterImpl::emit(&LogEvent::Prompt(PromptLog {
            level: LogLevel::Debug,
            action: PromptAction::Start,
        }));
        Self { _terminal: terminal, _reporter: PhantomData }
    }
}

impl<ReporterImpl: Reporter> Drop for PromptGuard<ReporterImpl> {
    fn drop(&mut self) {
        ReporterImpl::emit(&LogEvent::Prompt(PromptLog {
            level: LogLevel::Debug,
            action: PromptAction::End,
        }));
    }
}

#[cfg(test)]
mod tests;
