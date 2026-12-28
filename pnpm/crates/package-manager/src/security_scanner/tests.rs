use super::scanner_specifier;

#[test]
fn removes_credentials_and_query_parameters_but_keeps_git_revisions() {
    assert_eq!(
        scanner_specifier("git+https://user:secret@example.test/pkg?token=hidden#abc"),
        "git+https://example.test/pkg#abc",
    );
    assert_eq!(
        scanner_specifier("https://example.test/pkg?token=hidden"),
        "https://example.test/pkg",
    );
}
