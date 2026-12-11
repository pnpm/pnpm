use super::{
    CapabilitySelection,
    disambiguated_labels,
    pending_permissions,
};
use pnpm_config::{
    Config,
    PermissionCapability,
    SkillsPermission,
};
use pnpm_network::redact_specifier_for_display;
use pnpm_package_name::parse_dep_path_name_version;
use std::{
    collections::BTreeMap,
    fmt::Write as _,
};

/// The decisions and pending requests for the capabilities in `selection`.
pub(crate) fn render_permissions(
    config: &Config,
    selection: &CapabilitySelection,
) -> miette::Result<String> {
    let mut granted: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut denied: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if selection.contains(PermissionCapability::Build) {
        populate_build_permissions(&config.allow_builds, &mut granted, &mut denied);
    }
    if selection.contains(PermissionCapability::Skills) {
        populate_skills_permissions(&config.allow_skills, &mut granted, &mut denied);
    }

    let pending = pending_permissions_section(config, selection)?;
    let sections = [("Granted", &granted), ("Denied", &denied), ("Awaiting approval", &pending)];
    let labels: BTreeMap<&str, String> = disambiguated_labels(
        sections
            .iter()
            .flat_map(|(_, section)| section.keys())
            .map(String::as_str),
    )
    .into_iter()
    .map(|(key, label)| (key, with_exact_selector(key, label)))
    .collect();
    let mut output = String::new();
    for (title, section) in sections {
        render_section(&mut output, title, section, &labels);
    }
    if output.is_empty() {
        output.push_str("No packages have been approved, denied, or are awaiting approval\n");
    } else if !pending.is_empty() {
        let command = match selection.argument() {
            Some(argument) => format!("pnpm approve {argument}"),
            None => "pnpm approve".to_owned(),
        };
        writeln!(output, "\nRun \"{command}\" to review the packages awaiting approval.").expect(
            "write to a String",
        );
    }
    Ok(output)
}

fn populate_build_permissions(
    allow_builds: &std::collections::HashMap<String, bool>,
    granted: &mut BTreeMap<String, Vec<String>>,
    denied: &mut BTreeMap<String, Vec<String>>,
) {
    for (pkg, &allowed) in allow_builds {
        let section = if allowed { &mut *granted } else { &mut *denied };
        section
            .entry(pkg.clone())
            .or_default()
            .push("build".to_string());
    }
}

fn populate_skills_permissions(
    allow_skills: &std::collections::HashMap<String, SkillsPermission>,
    granted: &mut BTreeMap<String, Vec<String>>,
    denied: &mut BTreeMap<String, Vec<String>>,
) {
    for (pkg, decision) in allow_skills {
        let label = match decision {
            SkillsPermission::All(_) => "skills".to_string(),
            SkillsPermission::Chosen(chosen) => format!("skills ({})", chosen.join(", ")),
        };
        let section = if decision.links_any() { &mut *granted } else { &mut *denied };
        section
            .entry(pkg.clone())
            .or_default()
            .push(label);
    }
}

fn pending_permissions_section(
    config: &Config,
    selection: &CapabilitySelection,
) -> miette::Result<BTreeMap<String, Vec<String>>> {
    let mut pending = pending_permissions(config)?;
    pending.exclude_denied_builds(config)?;
    let mut pending = pending.by_package;
    selection.retain_in(&mut pending);
    Ok(pending
        .into_iter()
        .map(|(pkg, capabilities)| {
            (
                pkg,
                capabilities
                    .into_iter()
                    .map(|capability| capability.as_str().to_string())
                    .collect(),
            )
        })
        .collect())
}

/// `label` followed by `key` when a bare name cannot approve `key`, so the
/// listing shows the selector to pass to `pnpm approve`. A key holding
/// credentials or a query cannot be printed, and a redacted key would
/// select another dependency, so its selector is marked hidden instead.
fn with_exact_selector(key: &str, label: String) -> String {
    let Some((_, version)) = parse_dep_path_name_version(key) else {
        return label;
    };
    if !is_safe_to_print(version) {
        let base = label.replace(&format!(" [{key}]"), "");
        return format!("{base} [selector hidden]");
    }
    if node_semver::Version::parse(version).is_err() && !label.contains(key) {
        return format!("{label} [{key}]");
    }
    label
}

/// Whether `version` prints unchanged by display redaction and carries no
/// query, which can hold a token in any URL scheme.
fn is_safe_to_print(version: &str) -> bool {
    !version.contains('?') && redact_specifier_for_display(version) == version
}

/// One line per key of `section`, under its label from `labels`, so keys
/// sharing a short label stay distinguishable in and across sections.
fn render_section(
    output: &mut String,
    title: &str,
    section: &BTreeMap<String, Vec<String>>,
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
        .map(|(key, capabilities)| (labels[key.as_str()].as_str(), capabilities.join(", ")))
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
