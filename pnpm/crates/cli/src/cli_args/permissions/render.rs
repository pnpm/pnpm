use super::{
    CapabilitySelection,
    ListArgs,
    check::undecided_permissions,
    pending_permissions,
};
use crate::cli_args::approve_builds::{
    disambiguated_labels,
    hidden_selector,
    is_printable_selector,
};
use clap::ValueEnum;
use pnpm_config::{
    Config,
    PermissionCapability,
    SkillsPermission,
};
use pnpm_package_name::parse_dep_path_name_version;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
    path::Path,
};

/// A section of the permissions listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PermissionStatus {
    Granted,
    Denied,
    Pending,
}

impl PermissionStatus {
    const ALL: [Self; 3] = [Self::Granted, Self::Denied, Self::Pending];

    fn title(self) -> &'static str {
        match self {
            Self::Granted => "Granted",
            Self::Denied => "Denied",
            Self::Pending => "Awaiting approval",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Granted => "approved",
            Self::Denied => "denied",
            Self::Pending => "awaiting approval",
        }
    }
}

type Section<'a> = BTreeMap<String, Vec<ListedCapability<'a>>>;

#[derive(Serialize)]
struct ListedCapability<'a> {
    capability: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    skills: Option<&'a [String]>,
}

impl ListedCapability<'_> {
    fn label(&self) -> String {
        match self.skills {
            Some(chosen) => format!("{} ({})", self.capability, chosen.join(", ")),
            None => self.capability.to_string(),
        }
    }
}

fn recorded_decisions<'a>(config: &'a Config, selection: &CapabilitySelection) -> [Section<'a>; 2] {
    let mut granted = Section::new();
    let mut denied = Section::new();
    if selection.contains(PermissionCapability::Build) {
        populate_build_permissions(&config.allow_builds, &mut granted, &mut denied);
    }
    if selection.contains(PermissionCapability::Skills) {
        populate_skills_permissions(&config.allow_skills, &mut granted, &mut denied);
    }
    [granted, denied]
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PermissionReport<'a> {
    schema_version: u8,
    granted: Vec<PermissionRow<'a>>,
    denied: Vec<PermissionRow<'a>>,
    pending: Vec<PermissionRow<'a>>,
}

#[derive(Serialize)]
struct PermissionRow<'a> {
    selector: Option<&'a str>,
    #[serde(flatten)]
    permission: &'a ListedCapability<'a>,
}

fn json_rows<'a>(section: &'a Section<'_>) -> Vec<PermissionRow<'a>> {
    let mut rows = Vec::new();
    for (selector, permissions) in section {
        let selector = is_printable_selector(selector).then_some(selector.as_str());
        for permission in permissions {
            rows.push(PermissionRow { selector, permission });
        }
    }
    rows
}

pub(crate) fn render_permissions_json(
    config: &Config,
    manifest_dir: &Path,
    args: &ListArgs,
) -> miette::Result<String> {
    let selection = CapabilitySelection::of(&args.capabilities);
    let includes = |status| args.statuses.is_empty() || args.statuses.contains(&status);
    let [granted, denied] =
        if includes(PermissionStatus::Granted) || includes(PermissionStatus::Denied) {
            recorded_decisions(config, &selection)
        } else {
            Default::default()
        };
    // A build already granted but awaiting a rebuild needs no new decision.
    let pending = if includes(PermissionStatus::Pending) {
        pending_section(undecided_permissions(config, manifest_dir, &selection)?)
    } else {
        Section::new()
    };
    let report = PermissionReport {
        schema_version: 1,
        granted: if includes(PermissionStatus::Granted) { json_rows(&granted) } else { Vec::new() },
        denied: if includes(PermissionStatus::Denied) { json_rows(&denied) } else { Vec::new() },
        pending: json_rows(&pending),
    };
    Ok(serde_json::to_string(&report).expect("permissions report serializes"))
}

/// The decisions and pending requests for the capabilities in `selection`,
/// in the sections named by `statuses` (every section when empty).
pub(crate) fn render_permissions(
    config: &Config,
    selection: &CapabilitySelection,
    statuses: &[PermissionStatus],
) -> miette::Result<String> {
    let statuses = if statuses.is_empty() { &PermissionStatus::ALL[..] } else { statuses };
    let [granted, denied] = recorded_decisions(config, selection);
    let pending = if statuses.contains(&PermissionStatus::Pending) {
        pending_permissions_section(config, selection)?
    } else {
        BTreeMap::new()
    };
    let mut output = render_sections(statuses, [&granted, &denied, &pending]);
    if output.is_empty() {
        writeln!(output, "No packages are {}", describe_statuses(statuses)).expect(
            "write to a String",
        );
    } else if !pending.is_empty() {
        output.push_str("\nRun \"pnpm approve\" to review the packages awaiting approval.\n");
    }
    Ok(output)
}

/// The granted, denied, and pending `sections`, each rendered when
/// `statuses` names it.
fn render_sections(statuses: &[PermissionStatus], sections: [&Section<'_>; 3]) -> String {
    let [granted, denied, pending] = sections;
    // The pending rows are labelled from the pending keys alone, as the
    // approval prompt labels them, so a row reads the same in both.
    let decided_labels = selector_labels(granted.keys().chain(denied.keys()));
    let pending_labels = selector_labels(pending.keys());
    let labelled =
        [(granted, &decided_labels), (denied, &decided_labels), (pending, &pending_labels)];
    let mut output = String::new();
    for (status, (section, labels)) in PermissionStatus::ALL.into_iter().zip(labelled) {
        if statuses.contains(&status) {
            render_section(&mut output, status.title(), section, labels);
        }
    }
    output
}

/// `statuses` as "a, b, or c".
fn describe_statuses(statuses: &[PermissionStatus]) -> String {
    let words: Vec<&str> = PermissionStatus::ALL
        .into_iter()
        .filter(|status| statuses.contains(status))
        .map(PermissionStatus::description)
        .collect();
    match words.as_slice() {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [first, second] => format!("{first} or {second}"),
        [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
    }
}

fn populate_build_permissions<'a>(
    allow_builds: &std::collections::HashMap<String, bool>,
    granted: &mut Section<'a>,
    denied: &mut Section<'a>,
) {
    for (pkg, &allowed) in allow_builds {
        let section = if allowed { &mut *granted } else { &mut *denied };
        section
            .entry(pkg.clone())
            .or_default()
            .push(ListedCapability {
                capability: PermissionCapability::Build.as_str(),
                skills: None,
            });
    }
}

fn populate_skills_permissions<'a>(
    allow_skills: &'a std::collections::HashMap<String, SkillsPermission>,
    granted: &mut Section<'a>,
    denied: &mut Section<'a>,
) {
    for (pkg, decision) in allow_skills {
        let skills = match decision {
            SkillsPermission::All(_) => None,
            SkillsPermission::Chosen(chosen) => Some(chosen.as_slice()),
        };
        let section = if decision.links_any() { &mut *granted } else { &mut *denied };
        section
            .entry(pkg.clone())
            .or_default()
            .push(ListedCapability { capability: PermissionCapability::Skills.as_str(), skills });
    }
}

fn pending_permissions_section(
    config: &Config,
    selection: &CapabilitySelection,
) -> miette::Result<Section<'static>> {
    let mut pending = pending_permissions(config)?;
    pending.exclude_settled_requests(config)?;
    let mut pending = pending.by_package;
    selection.retain_in(&mut pending);
    Ok(pending_section(pending))
}

fn pending_section(pending: BTreeMap<String, super::Capabilities>) -> Section<'static> {
    pending
        .into_iter()
        .map(|(pkg, capabilities)| {
            (
                pkg,
                capabilities
                    .into_iter()
                    .map(|capability| ListedCapability {
                        capability: capability.as_str(),
                        skills: None,
                    })
                    .collect(),
            )
        })
        .collect()
}

/// The [`disambiguated_labels`] of `keys`, each with its selector.
fn selector_labels<'a>(keys: impl Iterator<Item = &'a String>) -> BTreeMap<&'a str, String> {
    disambiguated_labels(keys.map(String::as_str))
        .into_iter()
        .map(|(key, label)| (key, with_exact_selector(key, label)))
        .collect()
}

/// `label` followed by `key` when a bare name cannot approve `key`, so the
/// listing shows the selector to pass to `pnpm approve`. A key that cannot
/// be printed, and would select another dependency if redacted, is marked
/// hidden instead.
fn with_exact_selector(key: &str, label: String) -> String {
    if !is_printable_selector(key) {
        let hidden = hidden_selector(key);
        if label.contains(&hidden) {
            return label;
        }
        return format!("{label} {hidden}");
    }
    let needs_selector = parse_dep_path_name_version(key)
        .is_some_and(|(_, version)| node_semver::Version::parse(version).is_err());
    if needs_selector && !label.contains(key) {
        return format!("{label} [{key}]");
    }
    label
}

/// One line per key of `section`, under its label from `labels`.
fn render_section(
    output: &mut String,
    title: &str,
    section: &Section<'_>,
    labels: &BTreeMap<&str, String>,
) {
    if section.is_empty() {
        return;
    }
    if !output.is_empty() {
        output.push('\n');
    }
    let mut rows: Vec<(&str, String)> = section
        .iter()
        .map(|(key, capabilities)| (labels[key.as_str()].as_str(), capability_labels(capabilities)))
        .collect();
    rows.sort();
    let width = rows
        .iter()
        .map(|(label, _)| label.len())
        .max()
        .unwrap_or_default();
    output.push_str(title);
    output.push_str(":\n");
    for (label, capabilities) in rows {
        writeln!(output, "  {label:width$}  {capabilities}").expect("write to a String");
    }
}

fn capability_labels(capabilities: &[ListedCapability<'_>]) -> String {
    capabilities
        .iter()
        .map(ListedCapability::label)
        .collect::<Vec<_>>()
        .join(", ")
}
