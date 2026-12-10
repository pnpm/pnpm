use super::{
    composed_changelog_section,
    format_list_item,
    holds_list_item,
    list_item_continuations,
};
use crate::notes::publication_entry_lists;

#[test]
fn holds_a_whole_list_item() {
    let entry = format_list_item("Fixed foo.\nWith details.");
    let section = "### Patch Changes\n\n- Other.\n- Fixed foo.\n  With details.\n- Last.\n";
    assert!(holds_list_item(section, &entry));
}

#[test]
fn rejects_an_entry_that_only_starts_an_item_or_a_line() {
    let entry = format_list_item("Fixed foo.");
    assert!(!holds_list_item("- Fixed foo. Also bar.\n", &entry));
    assert!(!holds_list_item("- Fixed foo.\n  And more.\n", &entry));
    assert!(!holds_list_item("Text - Fixed foo.\n", &entry));
}

#[test]
fn an_item_ends_at_blank_lines_before_the_next_item() {
    let entry = format_list_item("Fixed foo.");
    assert!(holds_list_item("- Fixed foo.\n\n- Next.\n", &entry));
    assert!(holds_list_item("- Fixed foo.\n\n### Minor Changes\n", &entry));
}

#[test]
fn a_publication_item_lists_its_packages() {
    let entry = format_list_item("Shared fix.");
    let note =
        "### Patch Changes\n\n- Shared fix.\n\n  Packages: `a@1.0.1`, `b@2.0.1`\n\n- Other.\n";
    let continuations: Vec<&str> = list_item_continuations(note, &entry).collect();
    assert_eq!(continuations, ["\n\n  Packages: `a@1.0.1`, `b@2.0.1`"]);
    assert!(publication_entry_lists(continuations[0], "b@2.0.1"));
    assert!(!publication_entry_lists(continuations[0], "c@1.0.0"));
    assert!(!publication_entry_lists(continuations[0], "a@1.0.0"));
}

#[test]
fn a_publication_item_with_more_than_its_packages_line_lists_nothing() {
    let entry = format_list_item("Shared fix.");
    let note = "- Shared fix.\n\n  Packages: `a@1.0.1`, `b@1.0.1`\n  Extra details.\n";
    let continuations: Vec<&str> = list_item_continuations(note, &entry).collect();
    assert_eq!(continuations.len(), 1);
    assert!(!publication_entry_lists(continuations[0], "a@1.0.1"));
    assert!(!publication_entry_lists("\n\n  Packages: `a@1.0.1`, b@1.0.1", "a@1.0.1"));
}

const CHANGELOG: &str = "# a\n\n## 1.1.0\n\n### Minor Changes\n\n- Fixed.\n\n  ## Details\n\n  More.\n\n ## 1.0.0\n\n- Initial.\n";

#[test]
fn a_composed_section_keeps_its_entry_headings_and_ends_at_the_next_version() {
    assert_eq!(
        composed_changelog_section(CHANGELOG, "1.1.0"),
        Some("\n### Minor Changes\n\n- Fixed.\n\n  ## Details\n\n  More.\n\n"),
    );
}

#[test]
fn a_composed_section_is_none_without_its_heading() {
    assert_eq!(composed_changelog_section(CHANGELOG, "0.9.0"), None);
}
