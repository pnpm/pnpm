use super::{
    OutdatedDependencyOptions,
    OutdatedPackage,
    render::{
        render_json,
        render_recursive_json,
        render_recursive_table,
        sort_outdated,
    },
    workspace::{
        DependentProject,
        OutdatedInWorkspace,
    },
};
use crate::cli_args::{
    outdated::{
        OutdatedFormat,
        notes::with_notes,
        query::current_versions_from_importer,
        render::{
            DEPENDENTS_COLUMN_WIDTH,
            format_age,
            recursive_json_entries,
            render_dependents,
            render_latest,
            render_list,
            render_recursive_list,
            render_table,
            workspace_rows,
        },
    },
    release_notes::{
        UpgradeNotes,
        reader::VersionNote,
    },
};
use node_semver::Version;
use pnpm_lockfile::Lockfile;
use pnpm_package_manifest::DependencyGroup;
use std::path::PathBuf;
#[cfg(unix)]
use std::{
    ffi::OsString,
    os::unix::ffi::OsStringExt,
};
use text_block_macros::text_block;

fn ts(text: &str) -> jiff::Timestamp {
    text.parse().expect("parse timestamp")
}

fn v(text: &str) -> Version {
    text.parse().expect("parse semver")
}

fn pkg(name: &str, current: &str, target: &str, group: DependencyGroup) -> OutdatedPackage {
    OutdatedPackage {
        alias: name.to_string(),
        package_name: name.to_string(),
        belongs_to: group,
        current: v(current),
        target: v(target),
        wanted: v(current),
        github_action: false,
        metadata: crate::cli_args::outdated::query::OutdatedMetadata::default(),
    }
}

// A dependency resolved to a local `link:`/`file:`/`workspace:` ref has
// no lockfile-pinned semver, so `collect_outdated` drops it before any
// registry fetch even when its manifest specifier is a plain semver range.
#[test]
fn current_versions_record_local_refs_without_a_version() {
    let lockfile: Lockfile = serde_saphyr::from_str(text_block! {
        "lockfileVersion: '9.0'"
        "importers:"
        "  .:"
        "    devDependencies:"
        "      private-workspace-pkg:"
        "        specifier: ^1.0.0"
        "        version: link:../private-workspace-pkg"
        "      injected-pkg:"
        "        specifier: ^1.0.0"
        "        version: file:../injected-pkg"
        "      workspace-pkg:"
        "        specifier: ^1.0.0"
        "        version: workspace:../workspace-pkg"
        "      is-positive:"
        "        specifier: ^1.0.0"
        "        version: 1.0.0"
    })
    .expect("parse fixture lockfile");
    let versions = current_versions_from_importer(
        Some(&lockfile),
        Lockfile::ROOT_IMPORTER_KEY,
        &[DependencyGroup::Dev],
    );
    assert_eq!(versions.get("is-positive"), Some(&Some(v("1.0.0").into())));
    assert_eq!(versions.get("private-workspace-pkg"), Some(&None));
    assert_eq!(versions.get("injected-pkg"), Some(&None));
    assert_eq!(versions.get("workspace-pkg"), Some(&None));
}

#[test]
fn include_default_covers_all_three_groups() {
    let opts =
        OutdatedDependencyOptions { prod: false, dev: false, no_optional: false, optional: false };
    assert_eq!(
        opts.include(true),
        vec![DependencyGroup::Prod, DependencyGroup::Dev, DependencyGroup::Optional],
    );
}

#[test]
fn include_prod_keeps_dependencies_and_optional() {
    let opts =
        OutdatedDependencyOptions { prod: true, dev: false, no_optional: false, optional: false };
    assert_eq!(opts.include(true), vec![DependencyGroup::Prod, DependencyGroup::Optional]);
}

#[test]
fn include_dev_keeps_only_dev() {
    let opts =
        OutdatedDependencyOptions { prod: false, dev: true, no_optional: false, optional: false };
    assert_eq!(opts.include(true), vec![DependencyGroup::Dev]);
}

#[test]
fn include_no_optional_drops_optional() {
    let opts =
        OutdatedDependencyOptions { prod: false, dev: false, no_optional: true, optional: false };
    assert_eq!(opts.include(true), vec![DependencyGroup::Prod, DependencyGroup::Dev]);
}

#[test]
fn default_sort_orders_by_change_then_name() {
    let mut outdated = vec![
        pkg("breaking-z", "1.0.0", "2.0.0", DependencyGroup::Prod),
        pkg("fix-a", "1.0.0", "1.0.1", DependencyGroup::Prod),
        pkg("fix-b", "1.0.0", "1.0.1", DependencyGroup::Prod),
        pkg("feature-a", "1.0.0", "1.1.0", DependencyGroup::Prod),
    ];
    sort_outdated(&mut outdated, None);
    let order: Vec<&str> = outdated
        .iter()
        .map(|item| item.package_name.as_str())
        .collect();
    assert_eq!(order, vec!["fix-a", "fix-b", "feature-a", "breaking-z"]);
}

#[test]
fn json_report_has_expected_shape() {
    let outdated = vec![pkg("foo", "1.0.0", "2.0.0", DependencyGroup::Dev)];
    let value: serde_json::Value =
        serde_json::from_str(&render_json(&outdated, false)).expect("valid JSON");
    let entry = &value["foo"];
    assert_eq!(entry["current"], "1.0.0");
    assert_eq!(entry["latest"], "2.0.0");
    assert_eq!(entry["wanted"], "1.0.0");
    assert_eq!(entry["isDeprecated"], false);
    assert_eq!(entry["dependencyType"], "devDependencies");
    assert!(entry.get("latestManifest").is_none(), "latestManifest is --long only");
}

// Ports `deps/inspection/commands/test/outdated/renderLatest.test.ts`.
// Colors are emitted only on a TTY, so the captured (non-TTY) output is
// plain text here.
#[test]
fn render_latest_outdated_and_deprecated() {
    let mut item = pkg("foo", "0.0.1", "1.0.0", DependencyGroup::Prod);
    item.metadata.deprecated = Some("This package is deprecated".to_string());
    let output = render_latest(&item);
    assert!(output.contains("1.0.0"), "shows the latest version: {output}");
    assert!(output.contains("(deprecated)"), "flags the deprecation: {output}");
}

#[test]
fn render_latest_outdated_and_not_deprecated() {
    let item = pkg("foo", "0.0.1", "1.0.0", DependencyGroup::Prod);
    let output = render_latest(&item);
    assert!(output.contains("1.0.0"), "shows the latest version: {output}");
    assert!(!output.contains("(deprecated)"), "no deprecation marker: {output}");
}

/// Visible column indices of the box-drawing characters that carry a
/// vertical stroke, ignoring ANSI SGR escapes so a colored cell only counts
/// its glyphs. These are the column boundaries a well-aligned table keeps
/// identical on every row.
fn border_columns(line: &str) -> Vec<usize> {
    const VERTICAL_BORDERS: &[char] = &['│', '┌', '┐', '├', '┤', '┼', '└', '┘', '┬', '┴'];
    let mut columns = Vec::new();
    let mut chars = line.chars();
    let mut column = 0;
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            skip_sgr_escape(&mut chars);
            continue;
        }
        if VERTICAL_BORDERS.contains(&ch) {
            columns.push(column);
        }
        column += 1;
    }
    columns
}

/// Step past the rest of an ANSI escape sequence, which ends at its
/// first alphabetic byte.
fn skip_sgr_escape(chars: &mut std::str::Chars<'_>) {
    for escape in chars.by_ref() {
        if escape.is_ascii_alphabetic() {
            break;
        }
    }
}

fn assert_borders_aligned(table: &str) {
    let mut rows = table.lines();
    let expected = rows
        .next()
        .map(border_columns)
        .unwrap_or_default();
    assert!(!expected.is_empty(), "expected box-drawing borders in:\n{table}");
    for row in table.lines() {
        assert_eq!(
            border_columns(row),
            expected,
            "every row must place its vertical borders at the same columns:\n{table}",
        );
    }
}

// Enabling `tabled`'s `ansi` feature makes it size a colored cell by its
// visible glyphs, not its escape bytes; without it the columns and borders
// drift apart. Feed a modern-style table the kind of ANSI-colored cells the
// `outdated` renderers emit (a highlighted version segment, a dim group
// label, bright-blue headers) and confirm every vertical border lands on the
// same column. Coloring the cells directly (`owo_colors` unconditional
// styling) rather than forcing the global color override keeps the test free
// of process-global state, so it can't leak into or be perturbed by other
// tests running in the same binary.
#[test]
fn colored_table_borders_stay_aligned() {
    use owo_colors::OwoColorize;
    use tabled::{
        builder::Builder,
        settings::Style,
    };

    let header = ["Package", "Current", "Latest"].map(|name| name.bright_blue().to_string());
    let rows = [
        [
            format!("actions/checkout {}", "(github action)".dimmed()),
            "7.0.0".to_owned(),
            format!("7.0.{}", "1".green()),
        ],
        [
            format!("@typescript/native-preview {}", "(dev)".dimmed()),
            "1.0.0".to_owned(),
            "26.1.1".red().to_string(),
        ],
    ];

    let mut builder = Builder::default();
    builder.push_record(header);
    for row in rows {
        builder.push_record(row);
    }
    let mut table = builder.build();
    table.with(Style::modern());

    assert_borders_aligned(&table.to_string());
}

#[test]
fn json_report_long_includes_latest_manifest() {
    let mut item = pkg("foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    item.metadata.deprecated = Some("do not use".to_string());
    item.metadata.links.homepage = Some("https://example.com".to_string());
    item.metadata.published_at = Some(ts("2022-05-01T20:17:46.770Z"));
    let value: serde_json::Value =
        serde_json::from_str(&render_json(&[item], true)).expect("valid JSON");
    let manifest = &value["foo"]["latestManifest"];
    assert_eq!(manifest["version"], "2.0.0");
    assert_eq!(manifest["deprecated"], "do not use");
    assert_eq!(manifest["homepage"], "https://example.com");
    assert_eq!(manifest["publishedAt"], "2022-05-01T20:17:46.770Z");
    assert_eq!(value["foo"]["isDeprecated"], true);
}

#[test]
fn format_age_uses_the_largest_whole_unit() {
    let published = ts("2022-05-01T00:00:00Z");
    let at = |now: &str| format_age(published, ts(now));
    assert_eq!(at("2022-04-30T23:00:00Z"), "0m");
    assert_eq!(at("2022-05-01T00:01:59Z"), "1m");
    assert_eq!(at("2022-05-01T00:59:59Z"), "59m");
    assert_eq!(at("2022-05-01T01:00:00Z"), "1h");
    assert_eq!(at("2022-05-01T23:59:00Z"), "23h");
    assert_eq!(at("2022-05-03T00:00:00Z"), "2d");
    assert_eq!(at("2022-05-31T00:00:00Z"), "1mo");
    assert_eq!(at("2023-04-01T00:00:00Z"), "11mo");
    assert_eq!(at("2023-04-30T00:00:00Z"), "12mo");
    assert_eq!(at("2024-05-01T00:00:00Z"), "2y");
}

#[test]
fn long_table_shows_the_age_of_the_latest_version() {
    let mut dated = pkg("dated", "1.0.0", "2.0.0", DependencyGroup::Prod);
    dated.metadata.published_at = Some(ts("2022-05-01T00:00:00Z"));
    let undated = pkg("undated", "1.0.0", "2.0.0", DependencyGroup::Prod);
    let now = ts("2022-05-03T00:00:00Z");

    let long = render_table(&[dated, undated], true, now);
    eprintln!("{long}");
    assert!(long.contains("Age"), "--long adds the age column");
    assert!(long.contains(" 2d "), "the dated package shows its age: {long}");

    let short = render_table(&[pkg("dated", "1.0.0", "2.0.0", DependencyGroup::Prod)], false, now);
    assert!(!short.contains("Age"), "the age column is --long only: {short}");
}

#[test]
fn dependent_names_are_sanitized_for_terminal_output() {
    let entry = OutdatedInWorkspace {
        package: pkg("foo", "1.0.0", "2.0.0", DependencyGroup::Prod),
        dependents: vec![DependentProject {
            name: "app\n\t\u{1b}[2J".to_string(),
            location: PathBuf::from("packages/app"),
            declared_specifier: None,
        }],
        declaring_projects: None,
    };

    let dependents: Vec<&DependentProject> = entry.dependents.iter().collect();
    assert_eq!(render_dependents(&dependents), "app[2J");
}

// A dependency that a dozen workspace projects declare with different
// ranges lists all of them in one cell, which sizes the `Dependents` column
// past any terminal unless the cell wraps (column 3 wraps at 30 columns).
#[test]
fn recursive_table_wraps_the_dependents_column() {
    // The last dependent is one unbreakable name longer than the clamp, so the
    // rendered column lands on exactly `DEPENDENTS_COLUMN_WIDTH` rather than on
    // whatever width the shorter names happen to pack into.
    let long_name = "example-workspace-package-with-a-name-past-the-clamp";
    assert!(long_name.len() > DEPENDENTS_COLUMN_WIDTH);
    let entry = OutdatedInWorkspace {
        package: pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Prod),
        dependents: (1..=12)
            .map(|index| DependentProject {
                name: format!("example-workspace-package-{index:02}"),
                location: PathBuf::from(format!("packages/pkg-{index:02}")),
                declared_specifier: Some(format!("^3.0.{}", index % 2)),
            })
            .chain([DependentProject {
                name: long_name.to_string(),
                location: PathBuf::from("packages/pkg-long"),
                declared_specifier: None,
            }])
            .collect(),
        declaring_projects: None,
    };

    let table =
        render_recursive_table(&workspace_rows(&[entry]), false, jiff::Timestamp::UNIX_EPOCH);
    println!("{table}");
    assert_borders_aligned(&table);
    assert_eq!(last_column_width(&table), DEPENDENTS_COLUMN_WIDTH);

    let cells = last_column_cells(&table);
    let (heading, wrapped) = cells.split_first().expect("a heading and one row");
    assert_eq!(*heading, "Dependents");
    assert!(wrapped.len() > 1, "the dependents cell must wrap onto several lines");

    let rejoined = wrapped.concat();
    for index in 1..=12 {
        let name = format!("example-workspace-package-{index:02}");
        assert!(rejoined.contains(&name), "wrapping must not drop {name}");
    }
    assert!(rejoined.contains(long_name), "wrapping must not drop {long_name}");
}

fn workspace_entry(package: OutdatedPackage, dependents: &[(&str, &str)]) -> OutdatedInWorkspace {
    OutdatedInWorkspace {
        package,
        dependents: dependents
            .iter()
            .map(|(name, specifier)| DependentProject {
                name: (*name).to_string(),
                location: PathBuf::from(format!("packages/{name}")),
                declared_specifier: Some((*specifier).to_string()),
            })
            .collect(),
        declaring_projects: Some(dependents.len()),
    }
}

#[test]
fn recursive_table_omits_dependents_when_every_project_declares_the_same_range() {
    let entries = [
        workspace_entry(
            pkg("typescript", "5.4.5", "5.7.2", DependencyGroup::Dev),
            &[("app", "catalog:"), ("api", "catalog:"), ("web", "catalog:")],
        ),
        workspace_entry(
            pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Prod),
            &[("app", "^3.0.0")],
        ),
    ];

    let table =
        render_recursive_table(&workspace_rows(&entries), false, jiff::Timestamp::UNIX_EPOCH);
    println!("{table}");
    assert!(!table.contains("Dependents"), "{table}");
    assert!(!table.contains("app"), "{table}");
}

#[test]
fn recursive_list_names_the_projects_of_a_package_declared_with_several_ranges() {
    let entries = [
        workspace_entry(
            pkg("typescript", "5.3.3", "5.7.2", DependencyGroup::Dev),
            &[("api", "^5.3.0"), ("e2e", "^5.3.0")],
        ),
        workspace_entry(
            pkg("typescript", "5.4.5", "5.7.2", DependencyGroup::Dev),
            &[("web", "^5.4.0"), ("docs", "~5.4.0")],
        ),
        workspace_entry(
            pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Prod),
            &[("api", "^3.0.0"), ("web", "^3.0.0")],
        ),
    ];

    let list = render_recursive_list(&workspace_rows(&entries), false, jiff::Timestamp::UNIX_EPOCH);
    eprintln!("LIST:\n{list}\n");
    assert_eq!(
        list,
        text_block! {
            "typescript (dev)"
            "5.3.3 => 5.7.2"
            "Dependents: api, e2e"
            ""
            "typescript (dev)"
            "5.4.5 => 5.7.2"
            "Dependents: docs, web"
            ""
            "is-odd"
            "3.0.0 => 3.0.1"
        },
    );
}

#[test]
fn recursive_list_merges_dependency_types_of_one_version() {
    let entries = [
        workspace_entry(
            pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Prod),
            &[("api", "^3.0.0")],
        ),
        workspace_entry(
            pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Dev),
            &[("web", "^3.0.0")],
        ),
        workspace_entry(
            pkg("is-even", "1.0.0", "1.0.1", DependencyGroup::Dev),
            &[("api", "^1.0.0")],
        ),
        workspace_entry(
            pkg("is-even", "1.0.0", "1.0.1", DependencyGroup::Dev),
            &[("web", "1.0.0")],
        ),
    ];

    let list = render_recursive_list(&workspace_rows(&entries), false, jiff::Timestamp::UNIX_EPOCH);
    eprintln!("LIST:\n{list}\n");
    assert_eq!(
        list,
        text_block! {
            "is-odd"
            "3.0.0 => 3.0.1"
            ""
            "is-even (dev)"
            "1.0.0 => 1.0.1"
            "Dependents: api, web"
        },
    );
}

#[test]
fn recursive_list_names_the_projects_of_each_target_of_one_version() {
    let entries = [
        workspace_entry(
            pkg("is-odd", "3.0.0", "3.2.0", DependencyGroup::Prod),
            &[("api", "^3.0.0")],
        ),
        workspace_entry(
            pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Dev),
            &[("web", "~3.0.0")],
        ),
    ];

    let list = render_recursive_list(&workspace_rows(&entries), false, jiff::Timestamp::UNIX_EPOCH);
    eprintln!("LIST:\n{list}\n");
    assert_eq!(
        list,
        text_block! {
            "is-odd"
            "3.0.0 => 3.2.0"
            "Dependent: api"
            ""
            "is-odd (dev)"
            "3.0.0 => 3.0.1"
            "Dependent: web"
        },
    );
}

#[test]
fn recursive_list_names_the_outdated_projects_when_another_project_is_up_to_date() {
    let mut entry = workspace_entry(
        pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Prod),
        &[("api", "3.0.0")],
    );
    entry.declaring_projects = Some(2);

    let list = render_recursive_list(&workspace_rows(&[entry]), false, jiff::Timestamp::UNIX_EPOCH);
    eprintln!("LIST:\n{list}\n");
    assert_eq!(
        list,
        text_block! {
            "is-odd"
            "3.0.0 => 3.0.1"
            "Dependent: api"
        },
    );
}

#[test]
fn recursive_list_counts_every_specifier_of_a_project() {
    let entries = [
        workspace_entry(
            pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Prod),
            &[("api", "^3.0.0"), ("web", "^3.0.0")],
        ),
        workspace_entry(
            pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Dev),
            &[("api", "~3.0.0")],
        ),
    ];

    let list = render_recursive_list(&workspace_rows(&entries), false, jiff::Timestamp::UNIX_EPOCH);
    eprintln!("LIST:\n{list}\n");
    assert_eq!(
        list,
        text_block! {
            "is-odd"
            "3.0.0 => 3.0.1"
            "Dependents: api, web"
        },
    );
}

#[test]
fn recursive_json_keeps_one_entry_for_entries_that_differ_only_in_target() {
    let entries = [
        workspace_entry(
            pkg("is-odd", "3.0.0", "3.2.0", DependencyGroup::Prod),
            &[("api", "^3.0.0")],
        ),
        workspace_entry(
            pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Prod),
            &[("web", "~3.0.0")],
        ),
    ];

    let value: serde_json::Value =
        serde_json::from_str(&render_recursive_json(&recursive_json_entries(&entries), false))
            .expect("valid JSON");
    let dependents = value["is-odd"]["dependentPackages"].as_array().expect("one is-odd entry");
    assert_eq!(dependents.len(), 2, "{value}");
    assert_eq!(value["is-odd"]["latest"], "3.2.0");
}

#[test]
fn long_list_shows_the_age_of_the_latest_version() {
    let mut dated = pkg("dated", "1.0.0", "2.0.0", DependencyGroup::Prod);
    dated.metadata.published_at = Some(ts("2022-05-01T00:00:00Z"));
    let now = ts("2022-05-03T00:00:00Z");
    let long = render_list(std::slice::from_ref(&dated), true, now);
    assert!(long.contains("2.0.0 (2d old)"), "{long}");
    let short = render_list(&[dated], false, now);
    assert!(!short.contains(" old)"), "{short}");
}

#[test]
fn long_recursive_table_still_wraps_the_dependents_column() {
    let long_name = "example-workspace-package-with-a-name-past-the-clamp";
    let entry = workspace_entry(
        pkg("is-odd", "3.0.0", "3.0.1", DependencyGroup::Prod),
        &[(long_name, "^3.0.0"), ("api", "~3.0.0")],
    );

    let table =
        render_recursive_table(&workspace_rows(&[entry]), true, jiff::Timestamp::UNIX_EPOCH);
    println!("{table}");
    assert!(table.contains("Age"));
    assert!(table.contains("Dependents"), "{table}");
    assert!(!table.contains(long_name), "the dependents cell must wrap the name");
    let dependents_column: String = table
        .lines()
        .filter_map(|line| line.rsplit('│').nth(2))
        .map(str::trim)
        .collect();
    assert!(dependents_column.contains(long_name), "{dependents_column}");
}

fn last_column_cells(table: &str) -> Vec<&str> {
    table
        .lines()
        .filter_map(|line| line.rsplit('│').nth(1))
        .map(str::trim)
        .collect()
}

/// Content width of the table's rightmost column, excluding its border and
/// padding.
fn last_column_width(table: &str) -> usize {
    const PADDING: usize = 2;
    let borders = border_columns(
        table
            .lines()
            .next()
            .expect("top border"),
    );
    let [.., left, right] = borders[..] else {
        panic!("expected at least two column boundaries in:\n{table}");
    };
    right - left - 1 - PADDING
}

#[cfg(unix)]
#[test]
fn recursive_json_replaces_invalid_utf8_in_locations() {
    let entry = OutdatedInWorkspace {
        package: pkg("foo", "1.0.0", "2.0.0", DependencyGroup::Prod),
        dependents: vec![DependentProject {
            name: "app".to_string(),
            location: PathBuf::from(OsString::from_vec(b"packages/\xff-app".to_vec())),
            declared_specifier: None,
        }],
        declaring_projects: None,
    };

    let value: serde_json::Value =
        serde_json::from_str(&render_recursive_json(&recursive_json_entries(&[entry]), false))
            .expect("valid JSON");
    assert_eq!(value["foo"]["dependentPackages"][0]["location"], "packages/�-app");
}

#[test]
fn recursive_json_preserves_multiple_entries_for_same_package() {
    let entries = vec![
        OutdatedInWorkspace {
            package: pkg("is-negative", "1.0.0", "2.1.0", DependencyGroup::Prod),
            dependents: vec![DependentProject {
                name: "project-2".to_string(),
                location: PathBuf::from("/path/to/project-2"),
                declared_specifier: None,
            }],
            declaring_projects: None,
        },
        OutdatedInWorkspace {
            package: pkg("is-negative", "1.0.0", "2.1.0", DependencyGroup::Dev),
            dependents: vec![DependentProject {
                name: "project-3".to_string(),
                location: PathBuf::from("/path/to/project-3"),
                declared_specifier: None,
            }],
            declaring_projects: None,
        },
        OutdatedInWorkspace {
            package: pkg("is-positive", "1.0.0", "3.1.0", DependencyGroup::Prod),
            dependents: vec![
                DependentProject {
                    name: "project-1".to_string(),
                    location: PathBuf::from("/path/to/project-1"),
                    declared_specifier: None,
                },
                DependentProject {
                    name: "project-3".to_string(),
                    location: PathBuf::from("/path/to/project-3"),
                    declared_specifier: None,
                },
            ],
            declaring_projects: None,
        },
        OutdatedInWorkspace {
            package: pkg("is-positive", "2.0.0", "3.1.0", DependencyGroup::Prod),
            dependents: vec![DependentProject {
                name: "project-2".to_string(),
                location: PathBuf::from("/path/to/project-2"),
                declared_specifier: None,
            }],
            declaring_projects: None,
        },
        OutdatedInWorkspace {
            package: pkg("single-dep", "1.0.0", "2.0.0", DependencyGroup::Prod),
            dependents: vec![DependentProject {
                name: "project-1".to_string(),
                location: PathBuf::from("/path/to/project-1"),
                declared_specifier: None,
            }],
            declaring_projects: None,
        },
    ];

    let value: serde_json::Value =
        serde_json::from_str(&render_recursive_json(&recursive_json_entries(&entries), false))
            .expect("valid JSON");

    assert!(value.get("single-dep").is_some());
    assert_eq!(value["single-dep"]["current"], "1.0.0");

    assert!(value.get("is-negative@1.0.0").is_some());
    assert_eq!(value["is-negative@1.0.0"]["dependencyType"], "dependencies");

    assert!(value.get("is-negative@1.0.0 (dev)").is_some());
    assert_eq!(value["is-negative@1.0.0 (dev)"]["dependencyType"], "devDependencies");

    assert!(value.get("is-positive@1.0.0").is_some());
    assert_eq!(value["is-positive@1.0.0"]["current"], "1.0.0");

    assert!(value.get("is-positive@2.0.0").is_some());
    assert_eq!(value["is-positive@2.0.0"]["current"], "2.0.0");
}

#[test]
fn notes_go_into_the_json_entry_of_their_package() {
    let packages = [
        pkg("a", "1.0.0", "2.0.0", DependencyGroup::Prod),
        pkg("b", "1.0.0", "1.1.0", DependencyGroup::Prod),
    ];
    let refs: Vec<&OutdatedPackage> = packages.iter().collect();
    let notes = [
        None,
        Some(UpgradeNotes {
            versions: vec![VersionNote {
                version: "1.1.0".into(),
                text: Some("B.\u{1b}".into()),
                publication: None,
            }],
            publications: Vec::new(),
        }),
    ];
    let output =
        with_notes(r#"{"a": {}, "b": {}}"#.to_owned(), OutdatedFormat::Json, &refs, &notes);
    let report: serde_json::Value = serde_json::from_str(&output).expect("JSON");

    assert_eq!(report["a"].get("releaseNotes"), None);
    assert_eq!(report["b"]["releaseNotes"]["versions"][0]["notes"], "B.");

    let text = with_notes("table".to_owned(), OutdatedFormat::Table, &refs, &notes);
    assert_eq!(text, "table\n\nb 1.0.0 => 1.1.0\n  1.1.0:\n    B.");
}

/// Two aliases of one package at one version render as one JSON entry, so
/// the notes of a later package still go into its own entry.
#[test]
fn notes_find_their_json_entry_when_two_packages_share_one() {
    let mut alias_a = pkg("foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    alias_a.alias = "a".to_owned();
    let mut alias_b = pkg("foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    alias_b.alias = "b".to_owned();
    let packages = [alias_a, alias_b, pkg("bar", "1.0.0", "1.1.0", DependencyGroup::Prod)];
    let refs: Vec<&OutdatedPackage> = packages.iter().collect();
    let output = render_json(&packages, false);
    let entries = serde_json::from_str::<serde_json::Value>(&output).expect("JSON");
    assert_eq!(entries.as_object().map(serde_json::Map::len), Some(2), "{output}");
    let notes = [
        None,
        None,
        Some(UpgradeNotes {
            versions: vec![VersionNote {
                version: "1.1.0".into(),
                text: Some("Bar.".into()),
                publication: None,
            }],
            publications: Vec::new(),
        }),
    ];

    let report: serde_json::Value =
        serde_json::from_str(&with_notes(output, OutdatedFormat::Json, &refs, &notes))
            .expect("JSON");

    assert_eq!(report["bar"]["releaseNotes"]["versions"][0]["notes"], "Bar.");
    let foo = report
        .as_object()
        .expect("object")
        .iter()
        .find(|(key, _)| key.starts_with("foo"))
        .map(|(_, entry)| entry)
        .expect("foo entry");
    assert_eq!(foo.get("releaseNotes"), None);
}

/// The entry two packages share shows the last of them, so the notes of
/// the earlier one, for another target, do not go into it.
#[test]
fn a_shared_json_entry_gets_only_the_notes_of_the_package_it_shows() {
    let mut alias_a = pkg("foo", "1.0.0", "1.1.0", DependencyGroup::Prod);
    alias_a.alias = "a".to_owned();
    let mut alias_b = pkg("foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    alias_b.alias = "b".to_owned();
    let packages = [alias_a, alias_b];
    let refs: Vec<&OutdatedPackage> = packages.iter().collect();
    let output = render_json(&packages, false);
    let notes = [
        Some(UpgradeNotes {
            versions: vec![VersionNote {
                version: "1.1.0".into(),
                text: Some("Only a.".into()),
                publication: None,
            }],
            publications: Vec::new(),
        }),
        None,
    ];

    let report: serde_json::Value =
        serde_json::from_str(&with_notes(output, OutdatedFormat::Json, &refs, &notes))
            .expect("JSON");

    let entries = report.as_object().expect("object");
    assert_eq!(entries.len(), 1, "{report}");
    let (_, entry) = entries
        .iter()
        .next()
        .expect("one entry");
    assert_eq!(entry["latest"], "2.0.0", "the entry shows the later package: {report}");
    assert_eq!(entry.get("releaseNotes"), None, "{report}");
}

#[test]
fn outdated_validates_normalized_python_patterns_in_standalone_projects() {
    let project = tempfile::tempdir().unwrap();
    std::fs::write(
        project.path().join("pyproject.toml"),
        "[project]\nname = 'app'\nversion = '1.0'\ndependencies = ['Example_Name']\n",
    )
    .unwrap();
    let mut config = pnpm_config::Config::default();
    config.python.enabled = true;
    for selector in ["pkg:pypi/example.name", "pypi:EXAMPLE_NAME", "Example..*"] {
        super::filters::validate_package_patterns(
            [],
            &[project.path().to_owned()],
            &config,
            &[selector.to_owned()],
            &[DependencyGroup::Prod],
            true,
        )
        .unwrap();
    }
}
