use super::{
    AuditAdvisory,
    AuditArgs,
    AuditError,
    AuditFixObserver,
    AuditOutcome,
    AuditReport,
    FixContext,
    FixMethod,
    ReleaseAgeExclusions,
    VulnerabilityGuard,
    filter_advisories_for_fix,
    fix::fix_override,
    fix_with_update,
    format_fix_with_update_output,
    interactive_select,
    print_command_output,
    prune_ignored_ghsas,
    satisfies_including_prerelease,
};
use crate::{
    cli_args::{
        sanitize::sanitize_inline,
        update_changeset::{
            UpdateChangesetContext,
            changeset_enabled_by_setting,
        },
    },
    state::State,
};
use node_semver::Version;
use pnpm_config::Config;
use pnpm_package_manager::{
    ResolutionObserver,
    ResolvedPackageHint,
};
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::Reporter;
use pnpm_resolving_resolver_base::{
    GuardExhaustionPolicy,
    PackageVersionGuard,
    PackageVersionGuardDecision,
    PackageVersionGuardFuture,
};
use std::{
    collections::BTreeMap,
    sync::Arc,
};

/// Drop ignored GHSAs that no longer appear in the report, mirroring
/// pnpm's `audit.ignorePrune` handling.
fn prune_ignored_advisories(
    config: &Config,
    report: &AuditReport,
    settings_dir: &std::path::Path,
) -> miette::Result<()> {
    if !config.audit_ignore_prune.unwrap_or(false)
        || config.audit_config.ignore_ghsas.is_empty()
    {
        return Ok(());
    }
    let configured_ghsas = &config.audit_config.ignore_ghsas;
    let prune = prune_ignored_ghsas(configured_ghsas, report);
    report_pruned_ghsas(&prune.pruned);
    // Persist even when nothing was removed: `retained` may still differ
    // from the configured list (deduplicated or case-normalized), and the
    // file should always reflect the canonical form.
    if &prune.retained != configured_ghsas {
        pnpm_workspace_manifest_writer::set_audit_ignore_ghsas(settings_dir, &prune.retained)
            .map_err(|err| {
                miette::Report::new(err)
                    .wrap_err("write auditConfig.ignoreGhsas to pnpm-workspace.yaml")
            })?;
    }
    Ok(())
}

/// The pruned ids keep their original spelling from the
/// repository-controlled workspace manifest, so strip control characters
/// before they reach the terminal.
fn report_pruned_ghsas(pruned: &[String]) {
    if pruned.is_empty() {
        return;
    }
    pnpm_diagnostics::println!(
        "Removed {} unused ignored GHSA{}: {}",
        pruned.len(),
        if pruned.len() == 1 { "" } else { "s" },
        pruned
            .iter()
            .map(|ghsa| sanitize_inline(ghsa))
            .collect::<Vec<_>>()
            .join(", "),
    );
}

impl PackageVersionGuard for VulnerabilityGuard {
    fn check<'a>(&'a self, name: &'a str, version: &'a str) -> PackageVersionGuardFuture<'a> {
        Box::pin(async move {
            let rejected = self.ranges_by_name
                .get(name)
                .is_some_and(|ranges| {
                    version
                        .parse::<Version>()
                        .is_ok_and(|version| {
                            ranges
                                .iter()
                                .any(|range| satisfies_including_prerelease(&version, range))
                        })
                });
            Ok(if rejected {
                PackageVersionGuardDecision::Reject {
                    reason: format!("{name}@{version} is vulnerable"),
                }
            } else {
                PackageVersionGuardDecision::Allow
            })
        })
    }

    /// A package whose every in-range version is vulnerable stays on the
    /// version it would have resolved to anyway; `--fix update` then reports
    /// its advisories as remaining instead of failing the whole run.
    fn exhaustion_policy(&self) -> GuardExhaustionPolicy {
        GuardExhaustionPolicy::AcceptRejected
    }
}

impl ResolutionObserver for AuditFixObserver {
    fn on_resolved(&self, _hint: ResolvedPackageHint<'_>) {}

    fn package_version_guard(&self) -> Option<Arc<dyn PackageVersionGuard>> {
        Some(Arc::clone(&self.guard))
    }

    fn minimum_release_age_exclude_override(&self) -> Option<Vec<String>> {
        if self.age_excludes.is_empty() { None } else { Some(self.age_excludes.clone()) }
    }
}

fn append_age_excludes(output: &mut String, age_excludes: &[String]) {
    if !age_excludes.is_empty() {
        use std::fmt::Write as _;
        write!(
                        output,
                        "\n{} entries were added to minimumReleaseAgeExclude to allow installing the patched versions:\n{}\n",
                        age_excludes.len(),
                        age_excludes.join("\n"),
                    )
                    .expect("writing to a string cannot fail");
    }
}

impl AuditArgs {
    /// Apply the chosen fix method to the advisories that survive the
    /// audit-level, ignored-GHSA and interactive filters.
    pub(super) async fn run_fix<Reporter: self::Reporter + 'static>(
        &self,
        fix_method: FixMethod,
        state: &mut State,
        report: &AuditReport,
        context: &FixContext<'_>,
    ) -> miette::Result<AuditOutcome> {
        prune_ignored_advisories(state.config, report, context.settings_dir)?;
        let filtered = filter_advisories_for_fix(report, context.audit_level, state.config);
        let range_spec_style = RangeSpecStyle::from_save_options(
            state.config.save_exact,
            state.config.save_prefix.as_deref(),
        );
        let Some(filtered) = self.select_advisories(filtered, range_spec_style)? else {
            return Ok(AuditOutcome::Clean);
        };
        let release_age_exclusions =
            ReleaseAgeExclusions::from_skip_additions_flag(self.no_add_release_age_exclusions);
        match fix_method {
            FixMethod::Override => {
                let output =
                    fix_override(&filtered, state.config, context, release_age_exclusions).await?;
                print_command_output(&output);
                Ok(AuditOutcome::Clean)
            }
            FixMethod::Update => {
                run_fix_update::<Reporter>(state, &filtered, context, release_age_exclusions).await
            }
        }
    }

    /// The advisories a fix flow acts on. `None` when the interactive
    /// prompt was cancelled or selected nothing; there is nothing to fix.
    fn select_advisories(
        &self,
        filtered: BTreeMap<String, AuditAdvisory>,
        range_spec_style: RangeSpecStyle,
    ) -> miette::Result<Option<BTreeMap<String, AuditAdvisory>>> {
        if !self.interactive {
            return Ok(Some(filtered));
        }
        interactive_select(filtered, range_spec_style)
    }

    /// Resolve the `--fix` flag (and the `--interactive` implies-override
    /// rule) into a [`FixMethod`], treating `--fix=true` like a bare `--fix`.
    pub(super) fn resolve_fix_method(&self) -> miette::Result<Option<FixMethod>> {
        match self.fix.as_deref() {
            Some("override" | "true") => Ok(Some(FixMethod::Override)),
            Some("update") => Ok(Some(FixMethod::Update)),
            Some(value) => Err(AuditError::InvalidFixOption { value: value.to_string() }.into()),
            None if self.interactive => Ok(Some(FixMethod::Override)),
            None => Ok(None),
        }
    }

    /// Reject `--ignore` and `--ignore-unfixable` next to a fix flow.
    pub(super) fn reject_ignore_flags(&self) -> Result<(), AuditError> {
        let ignore_flag = if !self.advisories.ignore.is_empty() {
            "--ignore"
        } else if self.advisories.ignore_unfixable {
            "--ignore-unfixable"
        } else {
            return Ok(());
        };
        let fix_flag = if self.fix.is_some() { "--fix" } else { "--interactive" };
        Err(AuditError::FixWithIgnore { fix_flag, ignore_flag })
    }
}

async fn run_fix_update<Reporter: self::Reporter + 'static>(
    state: &mut State,
    filtered: &BTreeMap<String, AuditAdvisory>,
    context: &FixContext<'_>,
    release_age_exclusions: ReleaseAgeExclusions,
) -> miette::Result<AuditOutcome> {
    if filtered.is_empty() {
        let output = format_fix_with_update_output(&[], &[], filtered);
        print_command_output(&output);
        return Ok(AuditOutcome::Clean);
    }
    let changeset_context = changeset_enabled_by_setting(state.config)
        .then(|| UpdateChangesetContext::capture(state.config, state.manifest.path()))
        .transpose()?;
    let (fixed, remaining, age_excludes) = fix_with_update::<Reporter>(
        state,
        filtered,
        context.lockfile_dir,
        context.settings_dir,
        context.publish_infos,
        release_age_exclusions,
    )
    .await?;
    if let Some(changeset_context) = changeset_context {
        changeset_context.generate::<Reporter>()?;
    }
    let mut output = format_fix_with_update_output(&fixed, &remaining, filtered);
    append_age_excludes(&mut output, &age_excludes);
    print_command_output(&output);
    Ok(if remaining.is_empty() { AuditOutcome::Clean } else { AuditOutcome::Vulnerable })
}
