//! Ports `getUpdateChoices()` from
//! [`pnpm11/installing/commands/test/update/getUpdateChoices.test.ts`](https://github.com/pnpm/pnpm/blob/664d81d95b84d7fca2f91f737c5ab56e3784a81e/pnpm11/installing/commands/test/update/getUpdateChoices.test.ts).
//!
//! The layout follows the column widths pnpm gives `@zkochan/table`, so
//! these assert the shape the user sees: which groups appear, in what
//! order, which packages sit in each, and that every column lines up.

use super::{
    ChoiceGroup,
    column_widths,
    pad_row,
    update_choices,
};
use crate::cli_args::{
    outdated::{
        OutdatedPackage,
        TrustChange,
    },
    update_interactive::UpdateDetails,
};
use console::measure_text_width;
use node_semver::Version;
use pnpm_package_manifest::DependencyGroup;
use pnpm_resolving_npm_resolver::TrustEvidence;

fn v(text: &str) -> Version {
    text.parse().expect("parse semver")
}

fn pkg(
    alias: &str,
    package_name: &str,
    current: &str,
    target: &str,
    group: DependencyGroup,
) -> OutdatedPackage {
    OutdatedPackage {
        alias: alias.to_string(),
        package_name: package_name.to_string(),
        belongs_to: group,
        current: v(current),
        target: v(target),
        wanted: v(current),
        github_action: false,
        metadata: crate::cli_args::outdated::query::OutdatedMetadata::default(),
    }
}

/// The package each selectable row of a group updates, in order.
fn values(group: &ChoiceGroup) -> Vec<&str> {
    group.rows
        .iter()
        .filter_map(|row| row.value.as_deref())
        .collect()
}

/// The terminal column each selectable row's `❯` starts at, in order.
fn arrow_offsets(group: &ChoiceGroup) -> Vec<usize> {
    group.rows
        .iter()
        .skip(1)
        .map(|row| {
            measure_text_width(
                row.label
                    .split('❯')
                    .next()
                    .expect("row has an arrow"),
            )
        })
        .collect()
}

#[test]
fn groups_by_dependency_type_in_manifest_order() {
    let packages = [
        pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod),
        pkg("qar", "qar", "1.0.0", "1.2.0", DependencyGroup::Dev),
        pkg("zoo", "zoo", "1.1.0", "1.2.0", DependencyGroup::Dev),
        pkg("qaz", "qaz", "1.0.1", "1.2.0", DependencyGroup::Optional),
    ];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    let rendered: Vec<(&str, Vec<&str>)> = groups
        .iter()
        .map(|group| (group.message.as_str(), values(group)))
        .collect();
    assert_eq!(
        rendered,
        vec![
            ("dependencies", vec!["foo"]),
            ("devDependencies", vec!["qar", "zoo"]),
            ("optionalDependencies", vec!["qaz"]),
        ],
    );
}

/// Every group opens with a header row that names the columns and is not
/// selectable, pnpm renders it as a disabled entry.
#[test]
fn each_group_opens_with_an_unselectable_header() {
    let packages = [pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod)];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    let header = &groups[0].rows[0];
    assert_eq!(header.value, None);
    for column in ["Package", "Current", "Target", "URL"] {
        assert!(header.label.contains(column), "header is missing {column}: {}", header.label);
    }
}

/// The same package outdated under two dependency types is offered once.
/// pnpm deduplicates before grouping, and its key does not include the
/// dependency type, so the first group to claim the package keeps it.
#[test]
fn a_package_outdated_in_two_groups_is_offered_once() {
    let packages = [
        pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod),
        pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Dev),
    ];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].message, "dependencies");
    assert_eq!(values(&groups[0]), vec!["foo"]);
}

/// Differing versions make two entries distinct even under one name, so
/// both are offered.
#[test]
fn the_same_name_at_different_versions_is_offered_twice() {
    let packages = [
        pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Dev),
        pkg("qaz", "foo", "1.0.1", "1.2.0", DependencyGroup::Dev),
    ];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    // The row is labelled by package name but selects by alias, so the
    // npm-aliased entry updates `qaz` rather than the name it resolves to.
    assert_eq!(values(&groups[0]), vec!["foo", "qaz"]);
}

/// GitHub Actions are read out of `devDependencies` but form their own
/// group, titled the way pnpm titles it.
#[test]
fn github_actions_form_their_own_group() {
    let mut action =
        pkg("actions/checkout", "actions/checkout", "4.1.0", "4.2.2", DependencyGroup::Dev);
    action.github_action = true;
    let packages = [pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Dev), action];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    let rendered: Vec<(&str, Vec<&str>)> = groups
        .iter()
        .map(|group| (group.message.as_str(), values(group)))
        .collect();
    assert_eq!(
        rendered,
        vec![("devDependencies", vec!["foo"]), ("GitHub Actions", vec!["actions/checkout"])],
    );
}

/// A long version must not wrap the row onto a second line, and both
/// versions stay readable, the regression pnpm's
/// "handles long version strings without wrapping" case covers.
#[test]
fn a_long_version_keeps_the_row_on_one_line() {
    let packages = [pkg(
        "@typescript/native-preview",
        "@typescript/native-preview",
        "7.0.0-dev.20251209.1",
        "7.0.0-dev.20251214.1",
        DependencyGroup::Dev,
    )];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    let row = &groups[0].rows[1];
    assert_eq!(row.value.as_deref(), Some("@typescript/native-preview"));
    assert!(!row.label.contains('\n'), "row wrapped: {}", row.label);
    assert!(row.label.contains("7.0.0-dev.20251209.1"), "current missing: {}", row.label);
    assert!(row.label.contains("7.0.0-dev.20251214.1"), "target missing: {}", row.label);
}

/// Columns are padded to a common width, so the `❯` of every row in a
/// group starts at the same offset however wide the names are.
#[test]
fn columns_line_up_within_a_group() {
    let packages = [
        pkg(
            "a-very-long-package-name",
            "a-very-long-package-name",
            "1.0.0",
            "2.0.0",
            DependencyGroup::Prod,
        ),
        pkg("b", "b", "1.0.0", "2.0.0", DependencyGroup::Prod),
    ];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    let offsets = arrow_offsets(&groups[0]);
    assert_eq!(offsets[0], offsets[1]);
}

/// Each group is laid out on its own, so it is the minimum column widths
/// that keep the `❯` of one group under the `❯` of the next when their
/// names and versions differ in length, the misalignment the user sees
/// otherwise, since the groups sit one above the other in the prompt.
#[test]
fn columns_line_up_across_groups() {
    let packages = [
        pkg(
            "a-very-long-package-name",
            "a-very-long-package-name",
            "0.10.3",
            "0.10.5",
            DependencyGroup::Prod,
        ),
        pkg("b", "b", "1.0.0", "2.0.0", DependencyGroup::Dev),
    ];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    assert_eq!(groups.len(), 2);
    assert_eq!(arrow_offsets(&groups[0]), arrow_offsets(&groups[1]));
}

/// The header row is padded like the rows under it, so each column's
/// title starts where the column does. `Current` being right-aligned,
/// its title ends where its cells do.
#[test]
fn the_header_row_lines_up_with_its_rows() {
    let mut package = pkg("a", "a", "1.0.0", "2.0.0", DependencyGroup::Prod);
    package.metadata.links.homepage = Some("https://example.test/".to_string());
    package.metadata.workspace = Some("web".to_string());

    let groups = update_choices(&[&package], true, UpdateDetails::Long);

    let header = &groups[0].rows[0].label;
    let row = &groups[0].rows[1].label;
    assert_eq!(
        column_of(header, "Current") + "Current".len(),
        column_of(row, "1.0.0") + "1.0.0".len(),
        "Current is out of line:\n{header}\n{row}",
    );
    for (title, cell) in
        [("Target", "2.0.0"), ("Workspace", "web"), ("URL", "https://example.test/")]
    {
        assert_eq!(
            column_of(header, title),
            column_of(row, cell),
            "{title} is out of line:\n{header}\n{row}",
        );
    }
}

/// The terminal column `text` starts at in `line`.
fn column_of(line: &str, text: &str) -> usize {
    let start = line
        .find(text)
        .unwrap_or_else(|| panic!("{text:?} is missing from {line:?}"));
    measure_text_width(&line[..start])
}

/// Padding is counted in terminal columns rather than in `char`s, so a
/// name made of double-width characters (CJK, most emoji) does not push
/// the rest of its row out of line with its neighbours'.
#[test]
fn a_wide_name_does_not_shift_its_row() {
    let packages = [
        pkg("中文包名字", "中文包名字", "1.0.0", "2.0.0", DependencyGroup::Prod),
        pkg("party-🎉-pkg", "party-🎉-pkg", "1.0.0", "2.0.0", DependencyGroup::Prod),
        pkg("b", "b", "1.0.0", "2.0.0", DependencyGroup::Prod),
    ];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    let offsets = arrow_offsets(&groups[0]);
    assert_eq!(offsets, vec![offsets[0]; 3]);
}

/// The escapes colouring the target are not printed, so they must not
/// count toward its cell's width: a coloured cell would otherwise be
/// measured as wider than it renders and push the columns after it out.
///
/// [`colorize_target`] emits nothing when colour is off, which is how it
/// runs under test, so this drives the padding directly.
#[test]
fn colour_escapes_do_not_count_toward_a_cells_width() {
    let coloured = vec!["\u{1b}[31m2.0.0\u{1b}[0m".to_string(), "web".to_string()];
    let plain = vec!["2.0.0".to_string(), "web".to_string()];

    let widths = column_widths(&[coloured.clone(), plain.clone()]);

    assert_eq!(widths[0], "2.0.0".len());
    assert_eq!(
        measure_text_width(&pad_row(&coloured, &widths)),
        measure_text_width(&pad_row(&plain, &widths)),
    );
}

/// Nothing outdated means nothing to choose from.
#[test]
fn an_empty_set_produces_no_groups() {
    assert_eq!(update_choices(&[], false, UpdateDetails::Long), Vec::new());
}

/// Two manifest entries aliasing the same package are separate
/// dependencies: updating one must not silently drop the other, so both
/// are offered even though their package name and versions match.
#[test]
fn two_aliases_of_one_package_are_both_offered() {
    let packages = [
        pkg("a", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod),
        pkg("b", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod),
    ];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    assert_eq!(values(&groups[0]), vec!["a", "b"]);
}

/// Registry metadata reaches the prompt as a label, so control
/// characters are stripped: an escape sequence would corrupt the
/// prompt's redraw and a newline would split the row in two.
#[test]
fn control_characters_in_registry_metadata_are_stripped() {
    let mut package = pkg("foo", "foo\u{1b}[31m", "1.0.0", "2.0.0", DependencyGroup::Prod);
    package.metadata.links.homepage = Some("https://example.test/\u{1b}[2J\nEVIL".to_string());
    let packages = [package];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    let row = &groups[0].rows[1];
    assert!(!row.label.contains('\u{1b}'), "escape survived: {:?}", row.label);
    assert!(!row.label.contains('\n'), "newline survived: {:?}", row.label);
    assert!(row.label.contains("https://example.test/"), "url lost: {:?}", row.label);
}

/// Inside a workspace the list gains a `Workspace` column naming the
/// project each dependency was found in, so entries that differ by
/// version are tellable apart.
#[test]
fn a_workspace_run_names_the_project_each_row_came_from() {
    let mut in_app = pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    in_app.metadata.workspace = Some("app".to_string());
    let mut in_lib = pkg("foo", "foo", "1.1.0", "2.0.0", DependencyGroup::Prod);
    in_lib.metadata.workspace = Some("lib".to_string());
    let packages = [in_app, in_lib];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), true, UpdateDetails::Long);

    assert!(groups[0].rows[0].label.contains("Workspace"));
    assert!(groups[0].rows[1].label.contains("app"), "{}", groups[0].rows[1].label);
    assert!(groups[0].rows[2].label.contains("lib"), "{}", groups[0].rows[2].label);
}

/// Outside a workspace the column is absent, as upstream omits it when
/// workspaces are not enabled.
#[test]
fn a_single_project_run_has_no_workspace_column() {
    let mut package = pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    package.metadata.workspace = Some("solo".to_string());
    let packages = [package];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    assert!(!groups[0].rows[0].label.contains("Workspace"));
    assert!(!groups[0].rows[1].label.contains("solo"), "{}", groups[0].rows[1].label);
}

/// Entries that differ only by the project they came from collapse into
/// one row, because selecting it updates the package in every project,
/// so the row has to name all of them rather than whichever came first.
#[test]
fn a_collapsed_row_names_every_project_it_covers() {
    let mut in_web = pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    in_web.metadata.workspace = Some("web".to_string());
    let mut in_tooling = pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    in_tooling.metadata.workspace = Some("tooling".to_string());
    let packages = [in_web, in_tooling];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), true, UpdateDetails::Long);

    assert_eq!(values(&groups[0]), vec!["foo"]);
    assert!(groups[0].rows[1].label.contains("web, tooling"), "{}", groups[0].rows[1].label);
}

/// A dependency shared by every project of a large workspace would name
/// all of them, so past a bound the cell names the projects that fit and
/// counts the rest, keeping the row inside the terminal.
#[test]
fn a_row_shared_by_many_projects_counts_the_projects_that_do_not_fit() {
    let packages: Vec<OutdatedPackage> = (1..=12)
        .map(|index| {
            let mut package = pkg("is-odd", "is-odd", "3.0.0", "3.0.1", DependencyGroup::Prod);
            package.metadata.workspace = Some(format!("example-workspace-package-{index:02}"));
            package
        })
        .collect();

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), true, UpdateDetails::Long);

    let row = &groups[0].rows[1].label;
    assert_eq!(workspace_cell(row), "example-workspace-package-01, +11 more", "{row}");
}

/// Every project that fits within the bound is named before the rest are
/// counted.
#[test]
fn projects_that_fit_are_named_before_the_rest_are_counted() {
    let packages: Vec<OutdatedPackage> = ["app", "web", "lib", "docs", "e2e", "tooling", "website"]
        .into_iter()
        .map(|workspace| {
            let mut package = pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
            package.metadata.workspace = Some(workspace.to_string());
            package
        })
        .collect();

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), true, UpdateDetails::Long);

    let row = &groups[0].rows[1].label;
    assert_eq!(workspace_cell(row), "app, web, lib, docs, +3 more", "{row}");
}

/// A lone project is named in full however long its name is.
#[test]
fn a_lone_project_with_a_long_name_is_named_in_full() {
    let mut package = pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    package.metadata.workspace = Some("a-project-name-longer-than-the-column".to_string());

    let groups = update_choices(&[&package], true, UpdateDetails::Long);

    let row = &groups[0].rows[1].label;
    assert_eq!(workspace_cell(row), "a-project-name-longer-than-the-column", "{row}");
}

/// The `Workspace` cell of a row without a URL: the text after the
/// three-space gap that sets the column off.
fn workspace_cell(label: &str) -> &str {
    label
        .rsplit("   ")
        .next()
        .unwrap_or_default()
}

/// A project appearing twice for one dependency is named once.
#[test]
fn a_repeated_project_is_named_once() {
    let mut first = pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    first.metadata.workspace = Some("web".to_string());
    let mut second = pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    second.metadata.workspace = Some("web".to_string());
    let packages = [first, second];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), true, UpdateDetails::Long);

    assert!(!groups[0].rows[1].label.contains("web, web"), "{}", groups[0].rows[1].label);
}

/// Two projects on different versions of one dependency make two rows for
/// one alias, and each row shows the release notes of its own range.
#[test]
fn rows_of_one_alias_key_the_notes_of_their_own_range() {
    let packages = [
        pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod),
        pkg("foo", "foo", "1.5.0", "2.0.0", DependencyGroup::Prod),
    ];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    let keys: Vec<Option<String>> = groups[0].rows
        .iter()
        .map(|row| row.notes_key.clone())
        .collect();
    assert_eq!(
        keys,
        vec![
            None,
            Some(super::super::notes::notes_key(&packages[0])),
            Some(super::super::notes::notes_key(&packages[1])),
        ],
    );
    assert_ne!(keys[1], keys[2]);
}

fn with_trust(
    mut package: OutdatedPackage,
    current: Option<TrustEvidence>,
    target: Option<TrustEvidence>,
) -> OutdatedPackage {
    package.metadata.trust = Some(TrustChange { current, target });
    package.metadata.links.homepage = Some("https://example.test/".to_string());
    package
}

#[test]
fn trust_evidence_adds_a_trust_column_before_the_url() {
    let packages = [
        with_trust(
            pkg("kept", "kept", "1.0.0", "1.1.0", DependencyGroup::Prod),
            Some(TrustEvidence::Provenance),
            Some(TrustEvidence::Provenance),
        ),
        with_trust(
            pkg("gained", "gained", "1.0.0", "1.1.0", DependencyGroup::Prod),
            None,
            Some(TrustEvidence::TrustedPublisher),
        ),
        with_trust(
            pkg("unsigned", "unsigned", "1.0.0", "1.1.0", DependencyGroup::Prod),
            None,
            None,
        ),
    ];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    let header = &groups[0].rows[0].label;
    for (row, cell) in [(1, "provenance"), (2, "trusted publisher"), (3, "none")] {
        let label = &groups[0].rows[row].label;
        assert_eq!(column_of(header, "Trust"), column_of(label, cell), "{header}\n{label}");
        assert_eq!(column_of(header, "URL"), column_of(label, "https://"), "{header}\n{label}");
    }
}

#[test]
fn a_trust_downgrade_names_the_evidence_it_loses() {
    let packages = [with_trust(
        pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod),
        Some(TrustEvidence::TrustedPublisher),
        Some(TrustEvidence::Provenance),
    )];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    let label = &groups[0].rows[1].label;
    assert!(label.contains("provenance (was trusted publisher)"), "{label}");
}

/// A GitHub Action has no registry trust evidence, so its cell is empty
/// while the dependencies next to it still get the column.
#[test]
fn a_row_without_trust_evidence_leaves_its_cell_empty() {
    let mut action =
        pkg("actions/checkout", "actions/checkout", "4.0.0", "5.0.0", DependencyGroup::Dev);
    action.github_action = true;
    let packages = [
        with_trust(pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod), None, None),
        action,
    ];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    assert!(groups[1].rows[0].label.contains("Trust"), "{}", groups[1].rows[0].label);
    assert!(!groups[1].rows[1].label.contains("none"), "{}", groups[1].rows[1].label);
}

#[test]
fn no_trust_column_without_trust_evidence() {
    let packages = [pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod)];

    let groups = update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Long);

    assert!(!groups[0].rows[0].label.contains("Trust"), "{}", groups[0].rows[0].label);
}

#[test]
fn long_uses_repository_when_homepage_is_missing_and_sanitizes_urls() {
    let mut package = pkg("foo", "foo", "1.0.0", "2.0.0", DependencyGroup::Prod);
    package.metadata.links.repository = Some("https://example.com/\x1b[31mrepo\n".to_string());
    for homepage in [None, Some(String::new())] {
        package.metadata.links.homepage = homepage;
        let groups = update_choices(&[&package], false, UpdateDetails::Long);
        dbg!(&groups);
        assert!(groups[0].rows[1].label.ends_with("https://example.com/[31mrepo"));
        assert!(!groups[0].rows[1].label.contains(['\x1b', '\n']));
    }
    package.metadata.links.repository = None;
    let groups = update_choices(&[&package], false, UpdateDetails::Long);
    assert_eq!(groups[0].rows[1].label.split_whitespace().last(), Some("2.0.0"));
}

#[test]
fn choices_for_matching_names_select_only_their_ecosystem() {
    let packages = ["", "pypi:", "crate:"].map(|prefix| {
        let mut dep = pkg("example", "example", "1.0.0", "2.0.0", DependencyGroup::Prod);
        dep.metadata.update_prefix = prefix;
        dep
    });
    let groups =
        update_choices(&packages.iter().collect::<Vec<_>>(), false, UpdateDetails::Compact);
    assert_eq!(values(&groups[0]), ["example", "pypi:example", "crate:example"]);
}
