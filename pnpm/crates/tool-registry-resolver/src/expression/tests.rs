use super::{
    ExpressionError,
    VersionContext,
    evaluate,
};
use pretty_assertions::assert_eq;

fn check(expression: &str, version: &str) -> Result<bool, ExpressionError> {
    evaluate(expression, VersionContext { version, semver: version })
}

#[test]
fn a_literal_is_its_value() {
    assert_eq!(check("true", "v1.0.0"), Ok(true));
    assert_eq!(check("false", "v1.0.0"), Ok(false));
}

#[test]
fn semver_compares_the_version_without_its_prefix() {
    let context = VersionContext { version: "jq-1.7.1", semver: "1.7.1" };
    assert_eq!(evaluate(r#"semver("<= 1.7.1")"#, context), Ok(true));
    assert_eq!(evaluate(r#"semver("< 1.7.1")"#, context), Ok(false));
    assert_eq!(evaluate(r#"semver(">= 1.6, < 2")"#, context), Ok(true));
}

#[test]
fn a_tag_that_is_not_a_version_satisfies_no_semver_call() {
    assert_eq!(check(r#"semver("<= 1.0.0")"#, "nightly"), Ok(false));
    assert_eq!(check(r#"semver(">= 0.0.0")"#, "nightly"), Ok(false));
}

#[test]
fn version_is_compared_as_text() {
    assert_eq!(check(r#"Version == "v1.0.0""#, "v1.0.0"), Ok(true));
    assert_eq!(check(r#"Version != "v1.0.0""#, "v1.0.0"), Ok(false));
    assert_eq!(check(r#"Version in ["v0.9.0", "v1.0.0"]"#, "v1.0.0"), Ok(true));
    assert_eq!(check(r#"Version in ["v0.9.0"]"#, "v1.0.0"), Ok(false));
    assert_eq!(check(r#"Version startsWith "v1.""#, "v1.0.0"), Ok(true));
    assert_eq!(check(r#"Version endsWith "-rc""#, "v1.0.0"), Ok(false));
    assert_eq!(check(r#"Version contains ".0.""#, "v1.0.0"), Ok(true));
    assert_eq!(check(r#"Version matches "^v\\d+\\.\\d+\\.\\d+$""#, "v1.0.0"), Ok(true));
    assert_eq!(check(r#"SemVer == "v1.0.0""#, "v1.0.0"), Ok(true));
}

#[test]
fn both_spellings_of_the_logical_operators_are_read() {
    assert_eq!(check(r#"semver("< 1.0.0") || Version == "v1.5.0""#, "v1.5.0"), Ok(true));
    assert_eq!(check(r#"semver("< 1.0.0") or Version == "v1.5.0""#, "v1.5.0"), Ok(true));
    assert_eq!(check(r#"semver(">= 1.0.0") && semver("< 1.5.0")"#, "v1.5.0"), Ok(false));
    assert_eq!(
        check(r#"semver(">= 1.0.0") and not (Version startsWith "v2")"#, "v1.5.0"),
        Ok(true),
    );
    assert_eq!(
        check(r#"not (Version startsWith "v1") and semver(">= 1.0.0")"#, "v1.5.0"),
        Ok(false),
    );
    assert_eq!(
        check(
            r#"(semver(">= 2") && semver("< 3")) || (semver(">= 1.5") && semver("< 1.6"))"#,
            "v1.5.0"
        ),
        Ok(true),
    );
}

#[test]
fn a_prefix_is_trimmed_before_the_comparison() {
    let expression = r#"Version startsWith "cli-" and semverWithVersion(">= 1.2.0", trimPrefix(Version, "cli-"))"#;
    assert_eq!(check(expression, "cli-1.3.0"), Ok(true));
    assert_eq!(check(expression, "cli-1.1.0"), Ok(false));
    assert_eq!(check(expression, "lib-1.3.0"), Ok(false));
}

#[test]
fn an_unknown_form_is_an_error_that_quotes_it() {
    for expression in [
        "Version > 3",
        r#"semver("~> 1.0")"#,
        r#"Version == "v1.0.0"#,
        r#"upper(Version) == "V1""#,
        "Version",
        r#"Version == "a" Version"#,
    ] {
        assert_eq!(
            check(expression, "v1.0.0"),
            Err(ExpressionError::Unsupported(expression.to_string())),
            "{expression}",
        );
    }
}

#[test]
fn a_named_list_is_tested_item_by_item() {
    let filter = r#"let words = ["lsp", "nightly"]; not any(words, {Version matches #})"#;
    assert_eq!(check(filter, "v1.0.0"), Ok(true));
    assert_eq!(check(filter, "v1.0.0-nightly"), Ok(false));
    assert_eq!(check(r"any([], {Version matches #})", "v1.0.0"), Ok(false));
    assert!(check("Version == #", "v1.0.0").is_err());
    assert!(check("any(unknown, {true})", "v1.0.0").is_err());
}

#[test]
fn an_escape_other_than_a_quote_or_a_backslash_is_not_read() {
    assert_eq!(check(r#"Version matches "^v\\d+""#, "v12"), Ok(true));
    assert_eq!(check(r#"Version == "a\"b""#, r#"a"b"#), Ok(true));
    assert!(check(r#"Version == "\u0076""#, "v").is_err());
}

#[test]
fn a_constraint_that_cannot_be_read_fails_whatever_the_version_is() {
    assert!(check(r#"semver("~> 1.0")"#, "nightly").is_err());
    assert!(check(r#"semver("< 1.0.0, ~> 2")"#, "v2.0.0").is_err());
}

#[test]
fn a_nested_any_leaves_the_item_of_the_enclosing_one() {
    let nested = r#"any(["v1"], {any(["x"], {# == "x"}) and Version == #})"#;
    assert_eq!(check(nested, "v1"), Ok(true));
    assert_eq!(check(nested, "v2"), Ok(false));
}
