use super::{
    Approval,
    Capabilities,
    CapabilitySelection,
    PermissionCapability,
    decisions::{
        Decisions,
        PermissionVerdict,
    },
    partition_params,
    prompt_for_choices,
    selection::ALL_CAPABILITIES,
};
use crate::{
    cli_args::approve_builds::{
        ApproveBuildsError,
        Partition,
    },
    confirm_prompt::PromptAvailability,
};
use indexmap::IndexSet;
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

/// Decide the packages named in `params`. `pending` holds only the
/// requests for the capabilities in `selection`.
pub(super) fn named_approval<Reporter: self::Reporter>(
    params: &[String],
    pending: &BTreeMap<String, Capabilities>,
    selection: &CapabilitySelection,
    prompt: PromptAvailability,
) -> miette::Result<Option<Approval>> {
    let requests = requests_by_selector(pending);
    let pending_names = requests
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    let partition = partition_params(params, &pending_names);
    partition.reject_contradictions()?;
    if !partition.unknown.is_empty() {
        require_exact_selectors(&partition, pending)?;
        emit_global_warning::<Reporter>(&format!(
            "The following packages are not awaiting approval: {}",
            partition.unknown.join(", "),
        ));
    }
    let mut decisions = Decisions::new();
    for pkg in IndexSet::<_>::from_iter(partition.approved) {
        let Some(selected) = capabilities_to_grant(&pkg, &requests, selection, prompt)? else {
            return Ok(None);
        };
        if selected.is_empty() {
            pnpm_diagnostics::println!("No permissions selected for {pkg}.");
        } else {
            decisions.insert(pkg, PermissionVerdict::Grant.for_capabilities(&selected));
        }
    }
    for pkg in partition.denied {
        let denied = requests.get(&pkg).unwrap_or_else(|| selection.capabilities());
        let decided = PermissionVerdict::Deny.for_capabilities(denied);
        decisions.insert(pkg, decided);
    }
    Ok((!decisions.is_empty()).then_some(Approval { decisions, skills_dirs: Vec::new() }))
}

/// What approving `pkg` grants: what it requests, else the capabilities the
/// run named, else the user's choice. `None` when the prompt is cancelled.
fn capabilities_to_grant(
    pkg: &str,
    requests: &BTreeMap<String, Capabilities>,
    selection: &CapabilitySelection,
    prompt: PromptAvailability,
) -> miette::Result<Option<Capabilities>> {
    if let Some(requested) = requests.get(pkg).or_else(|| selection.named()) {
        return Ok(Some(requested.clone()));
    }
    choose_capabilities(pkg, prompt)
}

fn choose_capabilities(
    pkg: &str,
    prompt: PromptAvailability,
) -> miette::Result<Option<Capabilities>> {
    if !prompt.is_available() {
        return Err(miette::miette!(
            code = "ERR_PNPM_APPROVE_NON_INTERACTIVE",
            help = "Run pnpm approve in an interactive terminal outside CI, pass --capability to name the permissions to grant, or configure permissions explicitly.",
            "Choosing permissions for {pkg} before it requests any requires an interactive terminal"
        ));
    }
    let choices = ALL_CAPABILITIES.map(|capability| {
        let label = match capability {
            PermissionCapability::Build => "Run build scripts",
            PermissionCapability::Skills => "Provide agent skills",
        };
        (capability.as_str().to_owned(), label.to_owned())
    });
    let message = format!("Which permissions do you want to grant {pkg} in advance?");
    Ok(prompt_for_choices(&message, &choices)?
        .map(|selected| {
            ALL_CAPABILITIES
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
/// denies the name from every source. A Git selector whose commit is not
/// pending is rejected either way.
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
    let undecided = pending
        .keys()
        .filter(|key| !partition.approved.contains(key))
        .filter(|key| !partition.denied.contains(key));
    for key in undecided {
        let repo = git_repo_allow_build_key_from_dep_path(key);
        let by_commit = repo
            .as_deref()
            .is_some_and(|repo| unmatched_repos.contains(repo));
        if by_commit || is_approved_by_bare_name(key, &approved_names) {
            suggestions.insert(key.clone());
            suggestions.extend(repo.map(std::borrow::Cow::into_owned));
        }
    }
    if suggestions.is_empty() {
        return Ok(());
    }
    Err(ApproveBuildsError::ExactSelectorRequired(suggestions.into_iter().collect()).into())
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

/// Whether a bare name in `approved_names` approves the non-registry
/// dependency at `key`.
fn is_approved_by_bare_name(key: &str, approved_names: &BTreeSet<&str>) -> bool {
    parse_dep_path_name_version(key)
        .is_some_and(|(name, version)| {
            approved_names.contains(name) && node_semver::Version::parse(version).is_err()
        })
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
