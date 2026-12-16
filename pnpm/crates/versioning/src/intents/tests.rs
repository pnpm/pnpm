use std::path::Path;

use indexmap::IndexMap;
use pretty_assertions::assert_eq;

use super::{
    CHANGES_DIR,
    IntentBumpType,
    parse_change_intent,
    read_change_intents,
    write_change_intent,
};

#[test]
fn parses_the_changesets_file_format() {
    let content = "---\n\"@example/ui\": minor\n\"@example/core\": patch\n---\n\nAdded a `variant` prop to `Button`.\n";
    let intent = parse_change_intent(
        content,
        "brave-pandas-smile".to_owned(),
        Path::new("/x/brave-pandas-smile.md"),
    )
    .expect("intent parses");
    assert_eq!(
        intent.releases,
        IndexMap::from([
            ("@example/ui".to_string(), IntentBumpType::Minor),
            ("@example/core".to_string(), IntentBumpType::Patch),
        ]),
    );
    assert_eq!(intent.summary, "Added a `variant` prop to `Button`.");
}

#[test]
fn tolerates_a_utf8_bom_and_crlf_line_endings() {
    let content = "\u{FEFF}---\r\nfoo: patch\r\n---\r\n\r\nA fix.\r\n";
    let intent = parse_change_intent(content, "id".to_owned(), Path::new("/x/id.md"))
        .expect("intent parses");
    assert_eq!(intent.releases, IndexMap::from([("foo".to_string(), IntentBumpType::Patch)]));
    assert_eq!(intent.summary, "A fix.");
}

#[test]
fn rejects_an_invalid_bump_type() {
    let err =
        parse_change_intent("---\nfoo: gigantic\n---\nx", "id".to_owned(), Path::new("/x/id.md"))
            .expect_err("parse must fail");
    assert!(err.to_string().contains("invalid bump type"), "unexpected error: {err}");
}

#[test]
fn rejects_a_file_without_frontmatter() {
    let err = parse_change_intent("Just some text.", "id".to_owned(), Path::new("/x/id.md"))
        .expect_err("parse must fail");
    assert!(err.to_string().contains("no YAML frontmatter"), "unexpected error: {err}");
}

#[test]
fn comment_only_and_null_frontmatter_declare_no_releases() {
    for content in ["---\n# no bumps\n---\n\nA fix.\n", "---\nnull\n---\n\nA fix.\n"] {
        eprintln!("CASE: {content:?}");
        let intent =
            parse_change_intent(content, "id".to_owned(), Path::new("/x/id.md")).expect("parse");
        assert!(intent.releases.is_empty());
        assert_eq!(intent.summary, "A fix.");
    }
}

#[test]
fn write_change_intent_output_round_trips_through_read_change_intents() {
    let workspace = tempfile::tempdir().expect("create temp workspace");
    let releases = IndexMap::from([("@example/ui".to_string(), IntentBumpType::Minor)]);
    let id =
        write_change_intent(workspace.path(), &releases, "Added a thing.").expect("intent writes");
    let intents = read_change_intents(workspace.path()).expect("intents read");
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].id, id);
    assert_eq!(intents[0].releases, releases);
    assert_eq!(intents[0].summary, "Added a thing.");
}

#[test]
fn a_doubled_md_extension_keeps_its_own_intent_id() {
    let workspace = tempfile::tempdir().expect("create temp workspace");
    let changes_dir = workspace.path().join(CHANGES_DIR);
    std::fs::create_dir_all(&changes_dir).expect("create changes dir");
    std::fs::write(changes_dir.join("foo.md"), "---\npkg: major\n---\n").expect("write foo.md");
    std::fs::write(changes_dir.join("foo.md.md"), "---\npkg: patch\n---\n")
        .expect("write foo.md.md");

    let intents = read_change_intents(workspace.path()).expect("intents read");
    let ids: Vec<&str> = intents
        .iter()
        .map(|intent| intent.id.as_str())
        .collect();
    assert_eq!(ids, ["foo", "foo.md"]);
    assert_eq!(intents[0].releases["pkg"], IntentBumpType::Major);
    assert_eq!(intents[1].releases["pkg"], IntentBumpType::Patch);
}
