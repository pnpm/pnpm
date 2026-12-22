pub(super) mod json;

pub(super) use json::{
    recursive_json_entries,
    render_json,
    render_recursive_json,
    report_keys,
};
pub(super) use workspace_rows::{
    WorkspaceRow,
    workspace_rows,
};

use super::{
    OutdatedPackage,
    SortBy,
    TrustChange,
    workspace::{
        DependentProject,
        OutdatedInWorkspace,
    },
};
use crate::cli_args::sanitize::sanitize_inline;
use jiff::Timestamp;
use owo_colors::{
    OwoColorize,
    Stream,
};
use pnpm_package_manifest::DependencyGroup;
use pnpm_resolving_npm_resolver::TrustEvidence;
use pnpm_semver_include_prerelease::{
    VersionChange,
    classify_version_change,
    split_at_changed_field,
};
use std::io::Write;
use tabled::{
    builder::Builder,
    settings::{
        Modify,
        Style,
        Width,
        object::Columns,
    },
};

mod workspace_rows;

pub(super) fn write_output(output: &str) {
    let mut stdout = std::io::stdout();
    pnpm_diagnostics::stdout::check(writeln!(stdout, "{output}").and_then(|()| stdout.flush()));
}

/// Ascending sort priority for the default (non-`--sort-by name`) order:
/// no-change, fix, feature, breaking, then unknown last.
fn change_priority(change: VersionChange) -> u8 {
    match change {
        VersionChange::None => 0,
        VersionChange::Fix => 1,
        VersionChange::Feature => 2,
        VersionChange::Breaking => 3,
        VersionChange::Unknown => 4,
    }
}

pub(super) fn sort_outdated(outdated: &mut [OutdatedPackage], sort_by: Option<SortBy>) {
    outdated.sort_by(|left, right| compare_outdated(left, right, sort_by));
}

pub(super) fn sort_workspace_outdated(outdated: &mut [OutdatedInWorkspace]) {
    outdated.sort_by(|left, right| {
        compare_outdated(&left.package, &right.package, None)
            .then_with(|| {
                dependency_group_priority(left.package.belongs_to)
                    .cmp(&dependency_group_priority(right.package.belongs_to))
            })
    });
}

fn dependency_group_priority(group: DependencyGroup) -> u8 {
    match group {
        DependencyGroup::Optional => 0,
        DependencyGroup::Prod => 1,
        DependencyGroup::Dev => 2,
        DependencyGroup::Peer => 3,
    }
}

fn compare_outdated(
    left: &OutdatedPackage,
    right: &OutdatedPackage,
    sort_by: Option<SortBy>,
) -> std::cmp::Ordering {
    if sort_by == Some(SortBy::Name) {
        return left.package_name.cmp(&right.package_name);
    }
    let by_change = change_priority(classify_version_change(&left.current, &left.target))
        .cmp(&change_priority(classify_version_change(&right.current, &right.target)));
    by_change
        .then_with(|| left.package_name.cmp(&right.package_name))
        .then_with(|| {
            left.current_str()
                .cmp(&right.current_str())
        })
}

pub(super) fn render_table(outdated: &[OutdatedPackage], long: bool, now: Timestamp) -> String {
    if outdated.is_empty() {
        return String::new();
    }
    let mut header: Vec<String> = ["Package", "Current", "Latest"]
        .iter()
        .map(|h| bright_blue(h))
        .collect();
    if long {
        header.extend([bright_blue(AGE_HEADER), bright_blue("Details")]);
    }

    let mut builder = Builder::default();
    builder.push_record(header);
    for pkg in outdated {
        let mut row =
            vec![render_package_name(pkg), pkg.current_str().into_owned(), render_latest(pkg)];
        if long {
            row.extend([render_age(pkg, now), render_details(pkg)]);
        }
        builder.push_record(row);
    }
    let mut table = builder.build();
    table.with(Style::modern());
    table.to_string()
}

pub(super) fn render_list(outdated: &[OutdatedPackage], long: bool, now: Timestamp) -> String {
    outdated
        .iter()
        .map(|pkg| {
            let mut info = format!(
                "{}\n{}",
                bold(&render_package_name(pkg)),
                render_version_line(pkg, long.then_some(now)),
            );
            if long {
                let details = render_details(pkg);
                if !details.is_empty() {
                    info.push('\n');
                    info.push_str(&details);
                }
            }
            info
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A long `Dependents` cell wraps at this many columns, so it cannot push
/// the table past the terminal.
pub(super) const DEPENDENTS_COLUMN_WIDTH: usize = 30;

pub(super) fn render_recursive_table(
    rows: &[WorkspaceRow<'_>],
    long: bool,
    now: Timestamp,
) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let has_dependents = rows.iter().any(|row| row.dependents.is_some());
    let mut builder = Builder::default();
    builder.push_record(recursive_table_header(has_dependents, long));
    for row in rows {
        builder.push_record(recursive_table_cells(row, has_dependents, long, now));
    }
    let mut table = builder.build();
    table.with(Style::modern());
    if has_dependents {
        let dependents_column = if long { 4 } else { 3 };
        table.with(
            Modify::new(Columns::one(dependents_column))
                .with(Width::wrap(DEPENDENTS_COLUMN_WIDTH).keep_words(true)),
        );
    }
    table.to_string()
}

fn recursive_table_header(has_dependents: bool, long: bool) -> Vec<String> {
    ["Package", "Current", "Latest"]
        .into_iter()
        .chain(long.then_some(AGE_HEADER))
        .chain(has_dependents.then_some("Dependents"))
        .chain(long.then_some("Details"))
        .map(bright_blue)
        .collect()
}

fn recursive_table_cells(
    row: &WorkspaceRow<'_>,
    has_dependents: bool,
    long: bool,
    now: Timestamp,
) -> Vec<String> {
    let package = row.package;
    let mut cells = vec![
        render_name_with_label(package, row.dependency_type_label),
        package.current_str().into_owned(),
        render_latest(package),
    ];
    if long {
        cells.push(render_age(package, now));
    }
    if has_dependents {
        cells.push(
            row.dependents
                .as_deref()
                .map(render_dependents)
                .unwrap_or_default(),
        );
    }
    if long {
        cells.push(render_details(package));
    }
    cells
}

pub(super) fn render_recursive_list(
    rows: &[WorkspaceRow<'_>],
    long: bool,
    now: Timestamp,
) -> String {
    rows.iter()
        .map(|row| render_recursive_list_item(row, long, now))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn render_recursive_list_item(row: &WorkspaceRow<'_>, long: bool, now: Timestamp) -> String {
    let package = row.package;
    let mut lines = vec![
        bold(&render_name_with_label(package, row.dependency_type_label)),
        render_version_line(package, long.then_some(now)),
    ];
    if let Some(dependents) = &row.dependents {
        let label = if dependents.len() == 1 { "Dependent:" } else { "Dependents:" };
        lines.push(format!("{} {}", bold(label), render_dependents(dependents)));
    }
    let details = if long { render_details(package) } else { String::new() };
    if !details.is_empty() {
        lines.push(details);
    }
    lines.join("\n")
}

pub(super) fn render_dependents(dependents: &[&DependentProject]) -> String {
    let mut names: Vec<String> = dependents
        .iter()
        .map(|dependent| sanitize_inline(&dependent.name).into_owned())
        .collect();
    names.sort_unstable();
    names.join(", ")
}

fn render_package_name(pkg: &OutdatedPackage) -> String {
    render_name_with_label(pkg, dependency_type_label(pkg))
}

fn render_name_with_label(pkg: &OutdatedPackage, label: Option<&str>) -> String {
    match label {
        Some(label) => format!("{} {}", pkg.package_name, dimmed(&format!("({label})"))),
        None => pkg.package_name.clone(),
    }
}

/// The qualifier shown after a package name for anything but a production
/// dependency.
pub(super) fn dependency_type_label(pkg: &OutdatedPackage) -> Option<&'static str> {
    if pkg.github_action {
        return Some("github action");
    }
    match pkg.belongs_to {
        DependencyGroup::Dev => Some("dev"),
        DependencyGroup::Optional => Some("optional"),
        DependencyGroup::Peer => Some("peer"),
        DependencyGroup::Prod => None,
    }
}

/// The `target` version with the segment that changed highlighted, and
/// nothing else, the form the interactive update list shows, where a
/// deprecation is not part of the row.
pub(crate) fn colorize_target(pkg: &OutdatedPackage) -> String {
    let change = classify_version_change(&pkg.current, &pkg.target);
    if change == VersionChange::None {
        return pkg.target_str().into_owned();
    }
    colorize_version(&pkg.target_str(), change)
}

/// The interactive update list's `Trust` cell: the target version's
/// evidence, in yellow with the installed version's evidence beside it when
/// the target's is weaker. The `trustPolicy` gate has already set aside
/// such a target unless `trustPolicyExclude` exempts it.
pub(crate) fn render_trust_change(change: TrustChange) -> String {
    let target = trust_label(change.target);
    if change.target < change.current {
        return yellow(&format!("{target} (was {})", trust_label(change.current)));
    }
    match change.target {
        Some(_) => green(target),
        None => target.to_string(),
    }
}

fn trust_label(evidence: Option<TrustEvidence>) -> &'static str {
    match evidence {
        Some(TrustEvidence::StagedPublish) => "staged publish",
        Some(TrustEvidence::TrustedPublisher) => "trusted publisher",
        Some(TrustEvidence::Provenance) => "provenance",
        None => "none",
    }
}

pub(super) fn render_latest(pkg: &OutdatedPackage) -> String {
    let change = classify_version_change(&pkg.current, &pkg.target);
    if change == VersionChange::None {
        return if pkg.metadata.deprecated.is_some() {
            red_bold("Deprecated")
        } else {
            pkg.target_str().into_owned()
        };
    }
    let colored = colorize_version(&pkg.target_str(), change);
    if pkg.metadata.deprecated.is_some() {
        format!("{colored} {}", red("(deprecated)"))
    } else {
        colored
    }
}

/// Highlight the version field that changed and the fields after it.
fn colorize_version(text: &str, change: VersionChange) -> String {
    let Some((head, tail)) = split_at_changed_field(text, change) else {
        return text.to_string();
    };
    let painted = match change {
        VersionChange::Breaking => red(tail),
        VersionChange::Feature => yellow(tail),
        VersionChange::Fix | VersionChange::None | VersionChange::Unknown => green(tail),
    };
    format!("{head}{painted}")
}

const AGE_HEADER: &str = "Age";

/// The time from `published` to `now` in its largest whole unit: `45m`, `3h`,
/// `12d`, `5mo`, or `2y`. A month is 30 days and a year 365 days. A
/// `published` after `now` counts as `0m`.
pub(super) fn format_age(published: Timestamp, now: Timestamp) -> String {
    const UNITS: [(i64, &str); 4] =
        [(365 * 24 * 60, "y"), (30 * 24 * 60, "mo"), (24 * 60, "d"), (60, "h")];
    let minutes = (now.duration_since(published).as_secs() / 60).max(0);
    UNITS
        .iter()
        .find(|(unit_minutes, _)| minutes >= *unit_minutes)
        .map(|(unit_minutes, suffix)| format!("{}{suffix}", minutes / unit_minutes))
        .unwrap_or_else(|| format!("{minutes}m"))
}

fn render_age(pkg: &OutdatedPackage, now: Timestamp) -> String {
    pkg.metadata.published_at.map(|published| format_age(published, now)).unwrap_or_default()
}

/// `current => latest`, followed by the age of `latest` as of `age_at`.
fn render_version_line(pkg: &OutdatedPackage, age_at: Option<Timestamp>) -> String {
    let age = age_at
        .zip(pkg.metadata.published_at)
        .map(|(now, published)| format!(" ({} old)", format_age(published, now)))
        .unwrap_or_default();
    format!("{} {} {}{age}", pkg.current_str(), grey("=>"), render_latest(pkg))
}

fn render_details(pkg: &OutdatedPackage) -> String {
    let mut outputs = Vec::new();
    if let Some(reason) = &pkg.metadata.deprecated
        && !reason.is_empty()
    {
        outputs.push(red(&sanitize_inline(reason)));
    }
    if let Some(homepage) = &pkg.metadata.links.homepage {
        outputs.push(underline(&sanitize_inline(homepage)));
    }
    outputs.join("\n")
}

// Color helpers. Each is a no-op when stdout is not a terminal (piped or
// captured output), matching chalk's auto-disable so machine-readable
// output stays free of escape codes.
pub(super) fn bright_blue(text: &str) -> String {
    text.if_supports_color(Stream::Stdout, |t| t.bright_blue()).to_string()
}

pub(super) fn red(text: &str) -> String {
    text.if_supports_color(Stream::Stdout, |t| t.red()).to_string()
}

fn red_bold(text: &str) -> String {
    let style = owo_colors::Style::new().red().bold();
    text.if_supports_color(Stream::Stdout, |t| t.style(style))
        .to_string()
}

pub(super) fn green(text: &str) -> String {
    text.if_supports_color(Stream::Stdout, |t| t.green()).to_string()
}

fn yellow(text: &str) -> String {
    text.if_supports_color(Stream::Stdout, |t| t.yellow()).to_string()
}

fn grey(text: &str) -> String {
    text.if_supports_color(Stream::Stdout, |t| t.bright_black()).to_string()
}

fn bold(text: &str) -> String {
    text.if_supports_color(Stream::Stdout, |t| t.bold()).to_string()
}

pub(super) fn dimmed(text: &str) -> String {
    text.if_supports_color(Stream::Stdout, |t| t.dimmed()).to_string()
}

fn underline(text: &str) -> String {
    text.if_supports_color(Stream::Stdout, |t| t.underline()).to_string()
}
