pub(crate) use fix::{
    AuditFixObserver,
    PublishInfoLookup,
    VulnerabilityGuard,
    fetch_publish_times,
    filter_advisories_for_fix,
    fix_with_update,
    format_fix_with_update_output,
    ignore_vulnerabilities,
    interactive_select,
    prune_ignored_ghsas,
};
pub(crate) use importers::{
    LockedPackageRegistry,
    locked_package_registries,
};
pub(crate) use paths::{
    AuditPathIndex,
    PathInfo,
    build_audit_path_index,
    package_semver,
    package_version,
};
pub(crate) use render::{
    blue,
    bold,
    color_severity,
    green,
    red,
    render_json_report,
    render_text_report,
};
pub(crate) use report::{
    AuditAdvisory,
    AuditError,
    AuditReport,
    AuditVulnerabilityCounts,
    RawBulkAdvisory,
    bulk_response_to_audit_report,
    empty_audit_report,
    normalize_ghsa_id,
    sanitize_response_body,
};
pub(crate) use request::{
    AuditGraph,
    AuditIndexRequest,
    DepClass,
    DepKind,
    Edge,
    GraphImporter,
    Include,
    classify_graph,
    empty_packages,
    empty_snapshots,
    env_roots,
    importer_roots,
    lockfile_to_audit_request,
    root_included,
    walk_reachable,
};
pub(crate) use version_ranges::{
    infer_patched_versions,
    is_range_subset,
    min_version_from_range,
    patched_range_for_style,
    satisfies_including_prerelease,
    satisfies_safe,
};

#[cfg(target_family = "wasm")]
use crate::dialoguer_wasm::MultiSelect;
use crate::{
    State,
    cli_args::{
        install::resolve_bool_override,
        sanitize::sanitize_inline,
    },
};
use advisories::{
    audit,
    correct_inferred_patched_versions,
    filter_ignored_advisories,
    parse_audit_level,
    patch_fixes::{
        VerifiedLockfilePatches,
        filter_patched_advisories,
        verified_lockfile_patches,
    },
    remove_advisories_by_ghsa,
    severity_name,
    severity_number,
};
use clap::{
    Args,
    ValueEnum,
};
use derive_more::{
    Display,
    Error,
};
#[cfg(not(target_family = "wasm"))]
use dialoguer::MultiSelect;
use importers::{
    load_audited_lockfiles,
    signature_packages,
};
use jiff::Timestamp;

use miette::{
    Diagnostic,
    IntoDiagnostic,
};
use node_semver::{
    Range,
    Version,
};
use owo_colors::{
    OwoColorize,
    Stream,
};

use pnpm_config::{
    AuditLevel as ConfigAuditLevel,
    Config,
};
use pnpm_lockfile::{
    EnvLockfile,
    ImporterDepVersion,
    Lockfile,
    PackageKey,
    PackageMetadata,
    PeerEdgeGraph,
    PeerEdgeOptions,
    PeerSatisfactionEdges,
    PkgName,
    ResolvedDependencyMap,
    SnapshotEntry,
    SpecifierAndResolution,
};
use pnpm_network::{
    encode_package_name,
    send_with_retry,
};
use pnpm_package_manager::{
    ResolutionObserver,
    ResolvedPackageHint,
    Update,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_registry::RangeSpecStyle;
use pnpm_reporter::Reporter;
use pnpm_resolving_resolver_base::{
    GuardExhaustionPolicy,
    PackageVersionGuard,
    PackageVersionGuardDecision,
    PackageVersionGuardFuture,
    parse_packument_timestamp,
};

use serde::{
    Deserialize,
    Serialize,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
    },
    io::Write,
    path::Path,
    rc::Rc,
    sync::Arc,
};

mod fix;
mod importers;
mod paths;
mod render;
mod report;
mod request;
mod version_ranges;

mod deprecations;
mod engines;
mod origins;
mod signatures;

const MAX_PATHS_COUNT: usize = 3;
const MAX_PATHS_PER_FINDING: usize = 100;

#[derive(Debug, Args)]
#[expect(clippy::struct_excessive_bools, reason = "flags mirror `pnpm audit`'s CLI options")]
pub struct AuditArgs {
    /// Output audit report in JSON format.
    #[clap(long)]
    pub json: bool,
    /// --prod, --dev, and --no-optional.
    #[clap(flatten)]
    pub dependency_options: AuditDependencyOptions,
    /// Use exit code 0 if the registry responds with an error.
    #[clap(long = "ignore-registry-errors")]
    pub ignore_registry_errors: bool,
    /// Fix the audited vulnerabilities using the specified method:
    /// "override" or "update". "override" adds overrides to
    /// `pnpm-workspace.yaml` to force non-vulnerable versions; "update"
    /// re-resolves the lockfile to non-vulnerable versions. Defaults to
    /// "override" when no method is given.
    #[clap(long, value_name = "METHOD", num_args = 0..=1, default_missing_value = "override")]
    pub fix: Option<String>,
    /// Skip automatic additions to minimumReleaseAgeExclude during audit fixes.
    #[clap(long)]
    pub no_add_release_age_exclusions: bool,
    /// Show vulnerabilities and select which ones to fix interactively.
    #[clap(short = 'i', long)]
    pub interactive: bool,
    /// Audit subcommand: `signatures`, which verifies registry signatures
    /// for the installed packages, `deprecations`, which lists the
    /// installed packages their registry marks deprecated, or `engines`,
    /// which lists the installed packages that don't support the current
    /// Node.js version or platform.
    pub params: Vec<String>,
    #[clap(flatten)]
    pub advisories: AdvisoryFilterArgs,
}

#[derive(Debug, Clone, clap::Args)]
pub struct AdvisoryFilterArgs {
    /// Only print advisories with severity greater than or equal to this level.
    #[clap(long = "audit-level", value_enum)]
    pub audit_level: Option<AuditLevelArg>,
    /// Ignore a vulnerability by its GitHub advisory ID (e.g.
    /// GHSA-xxxx-xxxx-xxxx). May be repeated.
    #[clap(long, value_name = "GHSA")]
    pub ignore: Vec<String>,
    /// Ignore all vulnerabilities for which no fix exists.
    #[clap(long = "ignore-unfixable")]
    pub ignore_unfixable: bool,
}

/// What a fix flow needs beyond the report itself.
struct FixContext<'a> {
    audit_level: ConfigAuditLevel,
    lockfile_dir: &'a std::path::Path,
    settings_dir: &'a std::path::Path,
    publish_infos: &'a HashMap<String, PublishInfoLookup>,
}

#[derive(Clone, Copy)]
pub(crate) enum ReleaseAgeExclusions {
    AddForPatches,
    SkipAdditions,
}

impl ReleaseAgeExclusions {
    fn from_skip_additions_flag(skip_additions: bool) -> Self {
        if skip_additions { Self::SkipAdditions } else { Self::AddForPatches }
    }
}

/// Which `--fix` strategy to apply. Mirrors pnpm's `'override' | 'update'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FixMethod {
    Override,
    Update,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[clap(rename_all = "lowercase")]
pub enum AuditLevelArg {
    Info,
    Low,
    Moderate,
    High,
    Critical,
}

impl From<AuditLevelArg> for ConfigAuditLevel {
    fn from(value: AuditLevelArg) -> Self {
        match value {
            AuditLevelArg::Info => ConfigAuditLevel::Info,
            AuditLevelArg::Low => ConfigAuditLevel::Low,
            AuditLevelArg::Moderate => ConfigAuditLevel::Moderate,
            AuditLevelArg::High => ConfigAuditLevel::High,
            AuditLevelArg::Critical => ConfigAuditLevel::Critical,
        }
    }
}

#[derive(Debug, Args)]
#[expect(clippy::struct_excessive_bools, reason = "flags mirror `pnpm audit`'s CLI options")]
pub struct AuditDependencyOptions {
    /// Only audit "dependencies" and "optionalDependencies".
    #[clap(short = 'P', long, visible_alias = "production")]
    prod: bool,
    /// Only audit "devDependencies".
    #[clap(short = 'D', long)]
    dev: bool,
    /// Don't audit "optionalDependencies".
    #[clap(long, overrides_with = "optional")]
    no_optional: bool,
    /// Include "optionalDependencies".
    #[clap(long, overrides_with = "no_optional")]
    optional: bool,
}

impl AuditDependencyOptions {
    fn include(&self, config: &Config) -> Include {
        let mut dependencies = true;
        let mut dev_dependencies = true;
        let mut optional_dependencies =
            resolve_bool_override(self.optional, self.no_optional, config.optional);
        if self.prod {
            dev_dependencies = false;
        } else if self.dev {
            dependencies = false;
            optional_dependencies = false;
        }
        Include {
            dependencies,
            dev_dependencies,
            optional_dependencies,
            peer_edges: config.peer_edge_options(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditOutcome {
    Clean,
    Vulnerable,
}

impl AuditArgs {
    pub async fn run<Reporter: self::Reporter + 'static>(
        self,
        mut state: State,
    ) -> miette::Result<AuditOutcome> {
        if let Some(subcommand) = self.params.first() {
            return self.run_subcommand(subcommand, state).await;
        }

        let include = self.dependency_options.include(state.config);
        let audit_level = self.advisories.effective_level(state.config.audit_level);
        let fix_method = self.resolve_fix_method()?;
        if fix_method.is_some() {
            self.reject_ignore_flags()?;
        }

        let lockfile_dir = state.lockfile_dir().to_path_buf();
        // pnpm writes settings to `workspaceDir ?? rootProjectManifestDir`.
        let settings_dir =
            state.config.workspace_dir.clone().unwrap_or_else(|| lockfile_dir.clone());

        let Some((report, publish_infos, lockfile_patched_deps)) =
            self.fetch_report(&state, include, audit_level, &lockfile_dir).await?
        else {
            return Ok(AuditOutcome::Clean);
        };

        if let Some(fix_method) = fix_method {
            return self.run_fix::<Reporter>(
                fix_method,
                &mut state,
                &report,
                &FixContext {
                    audit_level,
                    lockfile_dir: &lockfile_dir,
                    settings_dir: &settings_dir,
                    publish_infos: &publish_infos,
                },
            )
            .await;
        }

        self.render_report(
            report,
            state.config,
            &settings_dir,
            audit_level,
            lockfile_patched_deps.as_ref(),
        )
    }

    fn render_report(
        &self,
        mut report: AuditReport,
        config: &Config,
        settings_dir: &Path,
        audit_level: ConfigAuditLevel,
        lockfile_patched_deps: Option<&VerifiedLockfilePatches>,
    ) -> miette::Result<AuditOutcome> {
        let patched = filter_patched_advisories(&mut report, config, lockfile_patched_deps);
        let ignored = if !self.advisories.ignore.is_empty() || self.advisories.ignore_unfixable {
            let saved = ignore_vulnerabilities(
                &report,
                config,
                settings_dir,
                &self.advisories.ignore,
                self.advisories.ignore_unfixable,
            )?;
            // stdout carries only the JSON report under `--json`.
            if self.json {
                pnpm_diagnostics::eprintln!("{}", saved.summary);
            } else {
                print_command_output(&saved.summary);
            }
            remove_advisories_by_ghsa(&mut report, &saved.ignore_ghsas)
        } else {
            filter_ignored_advisories(&mut report, config)
        };

        let output = if self.json {
            render_json_report(&report, audit_level)?
        } else {
            render_text_report(&report, audit_level, &ignored, &patched)
        };
        print_command_output(&output);

        Ok(audit_outcome(&report, audit_level))
    }

    /// `audit` takes at most one subcommand, `signatures`, `deprecations`,
    /// or `engines`.
    async fn run_subcommand(&self, subcommand: &str, state: State) -> miette::Result<AuditOutcome> {
        if !matches!(subcommand, "signatures" | "deprecations" | "engines") {
            return Err(AuditError::UnknownSubcommand { subcommand: subcommand.to_owned() }.into());
        }
        if self.params.len() > 1 {
            return Err(AuditError::UnknownSubcommand {
                subcommand: self.params
                    .iter()
                    .take(2)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" "),
            }
            .into());
        }
        match subcommand {
            "deprecations" => self.run_deprecations(state).await,
            "engines" => self.run_engines(&state),
            _ => self.run_signatures(state).await,
        }
    }

    /// Handle `audit engines`: list the installed packages that don't
    /// support the current Node.js version or platform. Exit code 1 (via
    /// [`AuditOutcome::Vulnerable`]) when any doesn't.
    fn run_engines(&self, state: &State) -> miette::Result<AuditOutcome> {
        let include = self.dependency_options.include(state.config);
        let lockfile_dir = state.lockfile_dir().to_path_buf();
        let Some(incompatible) = engines::find_incompatible(state, include, &lockfile_dir)? else {
            return Ok(AuditOutcome::Clean);
        };
        let output = if self.json {
            serde_json::to_string_pretty(&incompatible).into_diagnostic()?
        } else {
            engines::render_incompatible(&incompatible)
        };
        print_command_output(&output);
        Ok(if incompatible.is_empty() { AuditOutcome::Clean } else { AuditOutcome::Vulnerable })
    }

    /// Handle `audit deprecations`: list the installed packages their
    /// registry marks deprecated. Exit code 1 (via
    /// [`AuditOutcome::Vulnerable`]) when any is.
    async fn run_deprecations(&self, state: State) -> miette::Result<AuditOutcome> {
        let include = self.dependency_options.include(state.config);
        let lockfile_dir = state.lockfile_dir().to_path_buf();
        let Some(deprecated) = deprecations::find_deprecated(
            &state,
            include,
            &lockfile_dir,
            self.ignore_registry_errors,
        )
        .await?
        else {
            return Ok(AuditOutcome::Clean);
        };
        let output = if self.json {
            serde_json::to_string_pretty(&deprecated).into_diagnostic()?
        } else {
            deprecations::render_deprecations(&deprecated)
        };
        print_command_output(&output);
        Ok(if deprecated.is_empty() { AuditOutcome::Clean } else { AuditOutcome::Vulnerable })
    }

    /// Fetch the audit report. `None` when the selectors matched no project,
    /// or when a registry error was swallowed per `--ignore-registry-errors`,
    /// matching pnpm's catch around the `audit()` call; under `--json` the
    /// empty report has already been printed by then.
    ///
    /// Takes `state` by shared reference so the `--fix update` path can
    /// re-borrow it mutably once the report is in hand.
    async fn fetch_report(
        &self,
        state: &State,
        include: Include,
        audit_level: ConfigAuditLevel,
        lockfile_dir: &std::path::Path,
    ) -> miette::Result<
        Option<(AuditReport, HashMap<String, PublishInfoLookup>, Option<VerifiedLockfilePatches>)>,
    > {
        let Some((lockfile, env_lockfile)) = load_audited_lockfiles(state, lockfile_dir)? else {
            return Ok(None);
        };
        let lockfile = lockfile.as_ref();
        let lockfile_patched_deps =
            verified_lockfile_patches(lockfile, env_lockfile.as_ref(), include);
        match audit(
            lockfile,
            env_lockfile.as_ref(),
            include,
            state.config,
            state.http_client.as_ref(),
        )
        .await
        {
            Ok(mut report) => {
                let publish_infos = correct_inferred_patched_versions(
                    &mut report,
                    lockfile,
                    env_lockfile.as_ref(),
                    include,
                    state,
                )
                .await;
                Ok(Some((report, publish_infos, lockfile_patched_deps)))
            }
            Err(err) if self.ignore_registry_errors => {
                pnpm_diagnostics::eprintln!("{err}");
                let _ = std::io::stderr().flush();
                if self.json {
                    let report = empty_audit_report(lockfile, env_lockfile.as_ref(), include);
                    print_command_output(&render_json_report(&report, audit_level)?);
                }
                Ok(None)
            }
            Err(err) => Err(err.into()),
        }
    }

    /// Handle `audit signatures`: verify registry signatures for every
    /// installed package and print the report. Exit code 1 (via
    /// [`AuditOutcome::Vulnerable`]) when any signature is missing or invalid.
    /// Ports pnpm's `auditSignatures`.
    async fn run_signatures(&self, state: State) -> miette::Result<AuditOutcome> {
        let include = self.dependency_options.include(state.config);
        let lockfile_dir = state.lockfile_dir().to_path_buf();

        let Some(packages) = signature_packages(&state, include, &lockfile_dir)? else {
            return Ok(AuditOutcome::Clean);
        };
        if packages.is_empty() {
            return Err(AuditError::NoPackages.into());
        }

        let result =
            signatures::verify_signatures(&packages, state.config, state.http_client.as_ref())
                .await?;

        let output = if self.json {
            serde_json::to_string_pretty(&result).into_diagnostic()?
        } else {
            signatures::render_signature_verification_result(&result)
        };
        print_command_output(&output);

        Ok(if result.invalid.is_empty() && result.missing.is_empty() {
            AuditOutcome::Clean
        } else {
            AuditOutcome::Vulnerable
        })
    }
}

/// Whether the report holds an advisory at or above the configured
/// audit level.
fn audit_outcome(report: &AuditReport, audit_level: ConfigAuditLevel) -> AuditOutcome {
    if report.advisories
        .values()
        .any(|advisory| severity_number(advisory.severity) >= severity_number(audit_level))
    {
        AuditOutcome::Vulnerable
    } else {
        AuditOutcome::Clean
    }
}

/// Write one command result to stdout, appending the newline it lacks. Mirrors
/// pnpm's CLI, which terminates every command's output the same way and writes
/// nothing when a command produced none.
fn print_command_output(output: &str) {
    if output.is_empty() {
        return;
    }
    if output.ends_with('\n') {
        pnpm_diagnostics::print!("{output}");
    } else {
        pnpm_diagnostics::println!("{output}");
    }
    pnpm_diagnostics::stdout::check(std::io::stdout().flush());
}

#[cfg(test)]
mod tests;

mod advisories;

mod remediation;

impl AdvisoryFilterArgs {
    fn effective_level(&self, configured: Option<ConfigAuditLevel>) -> ConfigAuditLevel {
        self.audit_level
            .map(ConfigAuditLevel::from)
            .or(configured)
            .unwrap_or(ConfigAuditLevel::Low)
    }
}
