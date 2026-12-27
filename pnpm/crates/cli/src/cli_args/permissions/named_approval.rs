use super::{
    Approval,
    Capabilities,
    CapabilitySelection,
    decisions::{
        Decisions,
        PermissionVerdict,
    },
    selection::ALL_CAPABILITIES,
};
use crate::{
    cli_args::approve_builds::{
        ApproveBuildsError,
        Partition,
        partition_params,
        prompt_for_choices,
    },
    confirm_prompt::PromptAvailability,
};
use indexmap::IndexSet;
use pnpm_config::PermissionCapability;
use pnpm_package_name::{
    git_repo_allow_build_key_from_dep_path,
    is_git_repo_dep_path,
    parse_dep_path_name_version,
};
use pnpm_reporter::{
    Reporter,
    emit_global_warning,
};
use std::collections::{
    BTreeMap,
    BTreeSet,
};

/// The requests a named run decides, by approval key.
#[derive(Clone, Copy)]
pub(super) struct NamedRequests<'a> {
    /// The requests for the capabilities the run decides.
    pub(super) pending: &'a BTreeMap<String, Capabilities>,
    /// The requests an install recorded. A package that is only in `pending`
    /// has a deferred build, which does not tell what else it requests.
    pub(super) recorded: &'a BTreeMap<String, Capabilities>,
}

impl<'a> NamedRequests<'a> {
    pub(super) fn all_recorded(pending: &'a BTreeMap<String, Capabilities>) -> Self {
        Self { pending, recorded: pending }
    }
}

/// [`NamedRequests`], also by the repository selectors of Git packages.
struct RequestsBySelector {
    pending: BTreeMap<String, Capabilities>,
    recorded: BTreeMap<String, Capabilities>,
}

impl RequestsBySelector {
    fn of(NamedRequests { pending, recorded }: NamedRequests<'_>) -> Self {
        Self { pending: requests_by_selector(pending), recorded: requests_by_selector(recorded) }
    }

    /// What `pkg` requests, if an install recorded a request of it.
    fn recorded(&self, pkg: &str) -> Option<&Capabilities> {
        self.pending
            .get(pkg)
            .filter(|_| self.recorded.contains_key(pkg))
    }
}

/// Decide the packages named in `params`.
pub(super) fn named_approval<Reporter: self::Reporter>(
    params: &[String],
    named: NamedRequests<'_>,
    selection: &CapabilitySelection,
    denied_capabilities: &BTreeSet<PermissionCapability>,
    prompt: PromptAvailability,
) -> miette::Result<Option<Approval>> {
    let requests = RequestsBySelector::of(named);
    let pending_names = requests.pending
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    let partition = partition_params(params, &pending_names);
    partition.reject_contradictions()?;
    if !partition.unknown.is_empty() {
        require_exact_selectors(&partition, named.pending)?;
        warn_not_pending::<Reporter>(&partition.unknown, named.pending);
    }
    let mut decisions = Decisions::new();
    for pkg in IndexSet::<_>::from_iter(partition.approved) {
        let Some(selected) =
            capabilities_to_grant(&pkg, &requests, selection, denied_capabilities, prompt)?
        else {
            return Ok(None);
        };
        if selected.is_empty() {
            pnpm_diagnostics::println!("No permissions selected for {pkg}.");
        } else {
            decisions.insert(pkg, PermissionVerdict::Grant.for_capabilities(&selected));
        }
    }
    for pkg in partition.denied {
        let denied = requests.recorded(&pkg).unwrap_or_else(|| selection.capabilities());
        let decided = PermissionVerdict::Deny.for_capabilities(denied);
        decisions.insert(pkg, decided);
    }
    Ok((!decisions.is_empty()).then_some(Approval { decisions, skills_dirs: Vec::new() }))
}

/// Warn about the `unknown` arguments that name no pending dependency, not
/// even by its bare name.
fn warn_not_pending<Reporter: self::Reporter>(
    unknown: &[String],
    pending: &BTreeMap<String, Capabilities>,
) {
    let pending_names: BTreeSet<&str> = pending
        .keys()
        .filter_map(|key| parse_dep_path_name_version(key))
        .map(|(name, _)| name)
        .collect();
    let not_pending = unknown
        .iter()
        .filter(|name| !pending_names.contains(name.as_str()))
        .map(String::as_str)
        .collect::<Vec<_>>();
    if !not_pending.is_empty() {
        emit_global_warning::<Reporter>(&format!(
            "The following packages are not awaiting approval: {}",
            not_pending.join(", "),
        ));
    }
}

/// What approving `pkg` grants: what an install recorded for it, else the
/// capabilities the run named, else its deferred build, else the user's
/// choice. `None` when the prompt is cancelled.
fn capabilities_to_grant(
    pkg: &str,
    requests: &RequestsBySelector,
    selection: &CapabilitySelection,
    denied_capabilities: &BTreeSet<PermissionCapability>,
    prompt: PromptAvailability,
) -> miette::Result<Option<Capabilities>> {
    let known = requests
        .recorded(pkg)
        .or_else(|| selection.named())
        .or_else(|| requests.pending.get(pkg));
    if let Some(capabilities) = known {
        let allowed = capabilities
            .iter()
            .copied()
            .filter(|capability| !denied_capabilities.contains(capability))
            .collect();
        return Ok(Some(allowed));
    }
    choose_capabilities(pkg, denied_capabilities, prompt)
}

fn choose_capabilities(
    pkg: &str,
    denied_capabilities: &BTreeSet<PermissionCapability>,
    prompt: PromptAvailability,
) -> miette::Result<Option<Capabilities>> {
    let available: Vec<PermissionCapability> = ALL_CAPABILITIES
        .into_iter()
        .filter(|capability| !denied_capabilities.contains(capability))
        .collect();
    if available.is_empty() {
        return Ok(Some(Capabilities::new()));
    }
    if !prompt.is_available() {
        return Err(miette::miette!(
            code = "ERR_PNPM_APPROVE_NON_INTERACTIVE",
            help = "Run pnpm approve in an interactive terminal outside CI, pass --capability to name the permissions to grant, or configure permissions explicitly.",
            "Choosing permissions for {pkg} before it requests any requires an interactive terminal"
        ));
    }
    let choices: Vec<(String, String)> = available
        .iter()
        .map(|capability| {
            let label = match capability {
                PermissionCapability::Build => "Run build scripts",
                PermissionCapability::Skills => "Provide agent skills",
            };
            (capability.as_str().to_owned(), label.to_owned())
        })
        .collect();
    let message = format!("Which permissions do you want to grant {pkg} in advance?");
    Ok(prompt_for_choices(&message, &choices)?
        .map(|selected| {
            available
                .into_iter()
                .filter(|capability| {
                    selected
                        .iter()
                        .any(|key| key == capability.as_str())
                })
                .collect()
        }))
}

/// Reject an argument that cannot identify the pending dependency it names.
/// Only a default-registry version is approvable by a bare name, so a bare
/// name approving a Git, `file:`, `link:`, tarball, or named-registry
/// dependency needs its exact selector. A bare-name denial stays valid: it
/// denies the name from every source. A Git selector naming a commit that is
/// not pending, while another commit of its repository is, is rejected
/// either way.
fn require_exact_selectors(
    partition: &Partition,
    pending: &BTreeMap<String, Capabilities>,
) -> miette::Result<()> {
    let approved_names: BTreeSet<&str> = partition.unknown
        .iter()
        .filter(|name| partition.approved.contains(name))
        .map(String::as_str)
        .collect();
    let unmatched_repos = unmatched_git_repos(&partition.unknown);
    let mut suggestions = BTreeSet::new();
    for key in pending.keys() {
        let repo = git_repo_allow_build_key_from_dep_path(key);
        let by_commit = repo
            .as_deref()
            .is_some_and(|repo| unmatched_repos.contains(repo));
        if by_commit || is_ambiguous_bare_name_approval(key, partition, &approved_names) {
            suggestions.insert(key.clone());
            suggestions.extend(repo.map(std::borrow::Cow::into_owned));
        }
    }
    if suggestions.is_empty() {
        return Ok(());
    }
    Err(ApproveBuildsError::ExactSelectorRequired(suggestions.into_iter().collect()).into())
}

/// Whether a bare name in `approved_names` approves the non-registry
/// dependency at `key`, which no other argument decides.
fn is_ambiguous_bare_name_approval(
    key: &str,
    partition: &Partition,
    approved_names: &BTreeSet<&str>,
) -> bool {
    let decided = partition.approved
        .iter()
        .chain(&partition.denied)
        .any(|decided| decided == key);
    if decided {
        return false;
    }
    parse_dep_path_name_version(key)
        .is_some_and(|(name, version)| {
            approved_names.contains(name) && node_semver::Version::parse(version).is_err()
        })
}

/// The repositories of the Git selectors in `unknown`, whose commits are
/// not pending.
fn unmatched_git_repos(unknown: &[String]) -> BTreeSet<&str> {
    unknown
        .iter()
        .filter_map(|key| match key.split_once('#') {
            Some((repo, _)) if is_git_repo_dep_path(repo) => Some(repo),
            _ => None,
        })
        .collect()
}

fn requests_by_selector(
    pending: &BTreeMap<String, Capabilities>,
) -> BTreeMap<String, Capabilities> {
    let mut requests = pending.clone();
    for (key, capabilities) in pending {
        if let Some(repo) = git_repo_allow_build_key_from_dep_path(key) {
            requests
                .entry(repo.into_owned())
                .or_default()
                .extend(capabilities);
        }
    }
    requests
}
