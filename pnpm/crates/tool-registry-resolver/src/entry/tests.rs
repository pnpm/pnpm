use super::{
    Entry,
    EntryError,
};
use crate::expression::ExpressionError;
use pretty_assertions::assert_eq;
use text_block_macros::text_block_fnl;

const TOOL: &str = text_block_fnl! {
    "packages:"
    "  - type: github_release"
    "    repo_owner: acme"
    "    repo_name: tool"
    r#"    version_constraint: "false""#
    "    version_overrides:"
    r#"      - version_constraint: semver("< 1.0.0")"#
    "        no_asset: true"
    r#"      - version_constraint: semver("< 2.0.0")"#
    "        asset: tool_{{.OS}}_{{.Arch}}.tar.gz"
    "        format: tar.gz"
    "        replacements:"
    "          amd64: x86_64"
    "        overrides:"
    "          - goos: windows"
    "            format: zip"
    "            replacements:"
    "              windows: win"
    r#"      - version_constraint: "true""#
    "        asset: tool-{{.OS}}-{{.Arch}}"
    "        format: raw"
    "        overrides:"
    "          - goos: linux"
    "            asset: tool-{{.OS}}-{{.Arch}}-musl"
    "            variants:"
    "              - key: libc"
    "                value: musl"
};

fn for_version(version: &str) -> Entry {
    Entry::parse(TOOL)
        .unwrap()
        .for_version(version)
        .unwrap()
}

#[test]
fn the_first_override_whose_constraint_holds_decides() {
    assert!(for_version("v0.9.0").flag("no_asset"));
    assert_eq!(for_version("v1.5.0").text("format"), Some("tar.gz"));
    assert_eq!(for_version("v2.0.0").text("format"), Some("raw"));
    assert_eq!(for_version("v2.0.0").text("repo_owner"), Some("acme"));
    assert_eq!(for_version("v2.0.0").value("version_overrides"), None);
}

#[test]
fn an_entry_without_a_constraint_applies_to_every_version() {
    let entry =
        Entry::parse("packages:\n  - type: http\n    url: https://example.com/a\n").unwrap();
    assert_eq!(
        entry
            .for_version("1")
            .unwrap()
            .text("type"),
        Some("http"),
    );
}

#[test]
fn a_constraint_that_cannot_be_read_is_an_error() {
    let yaml = "packages:\n  - version_constraint: \"false\"\n    version_overrides:\n      - version_constraint: Version > 3\n";
    assert_eq!(
        Entry::parse(yaml).unwrap().for_version("1"),
        Err(EntryError::Constraint(ExpressionError::Unsupported("Version > 3".to_string()))),
    );
}

#[test]
fn the_first_override_that_applies_replaces_fields_and_adds_replacements() {
    let is_windows = |item: &serde_json::Map<String, serde_json::Value>| {
        item.get("goos").and_then(serde_json::Value::as_str) == Some("windows")
    };
    let windows = for_version("v1.5.0").with_first_override(is_windows);
    assert_eq!(windows.text("format"), Some("zip"));
    assert_eq!(windows.text("goos"), None);
    assert_eq!(
        windows.value("replacements"),
        Some(&serde_json::json!({"amd64": "x86_64", "windows": "win"})),
    );
    let other = for_version("v1.5.0").with_first_override(|_| false);
    assert_eq!(other.text("format"), Some("tar.gz"));
    assert_eq!(other.value("overrides"), None);
}

#[test]
fn an_entry_says_whether_it_tells_the_c_libraries_apart() {
    assert!(for_version("v2.0.0").names_libc());
    assert!(!for_version("v1.5.0").names_libc());
}

#[test]
fn a_document_without_a_tool_is_an_error() {
    for yaml in ["", "packages: []", "packages:\n  - text", "not: [yaml"] {
        assert_eq!(Entry::parse(yaml), Err(EntryError::Empty), "{yaml}");
    }
}

#[test]
fn an_override_with_its_own_prefix_applies_only_to_tags_that_have_it() {
    let yaml = text_block_fnl! {
        "packages:"
        "  - version_prefix: fmt_v"
        r#"    version_constraint: "false""#
        "    version_overrides:"
        r#"      - version_constraint: semver("<= 9.0.0")"#
        "        version_prefix: apps_v"
        "        asset: old"
        r#"      - version_constraint: "true""#
        "        asset: new"
    };
    let entry = Entry::parse(yaml).unwrap();
    assert_eq!(
        entry
            .for_version("fmt_v1.0.0")
            .unwrap()
            .text("asset"),
        Some("new"),
    );
    let old = entry.for_version("apps_v1.0.0").unwrap();
    assert_eq!(old.text("asset"), Some("old"));
    assert_eq!(old.version_context("apps_v1.0.0").semver, "1.0.0");
    assert_eq!(
        entry
            .for_version("fmt_v1.0.0")
            .unwrap()
            .version_context("fmt_v1.0.0")
            .semver,
        "1.0.0",
    );
}

#[test]
fn a_tag_without_the_prefix_of_any_rule_is_not_a_version_of_the_tool() {
    let entry = Entry::parse(text_block_fnl! {
        "packages:"
        "  - version_prefix: cli-"
        r#"    version_constraint: semver(">= 2.0.0")"#
        "    version_overrides:"
        r#"      - version_constraint: "true""#
        "        no_asset: true"
    })
    .unwrap();
    let rule = |tag: &str| entry.tag_rule(tag).unwrap();
    assert!(rule("cli-v2.1.0").is_some_and(|rule| rule.is_installable()));
    assert!(rule("cli-v1.0.0").is_some_and(|rule| !rule.is_installable()));
    assert!(rule("lib-v2.1.0").is_none());
    assert_eq!(entry.version_prefixes(), ["cli-"]);
}
