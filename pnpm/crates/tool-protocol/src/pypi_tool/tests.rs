use super::{
    PypiToolRequest,
    pypi_specifiers_admit,
    pypi_version_specifiers,
};
use pretty_assertions::assert_eq;

#[test]
fn a_distribution_is_named_before_its_specifiers() {
    assert_eq!(
        PypiToolRequest::parse("pypi:pre-commit@>=4,<5"),
        Some(PypiToolRequest { name: "pre-commit", specifiers: ">=4,<5" }),
    );
    assert_eq!(
        PypiToolRequest::parse("pypi:ruff"),
        Some(PypiToolRequest { name: "ruff", specifiers: "" }),
    );
}

#[test]
fn any_other_specifier_names_no_distribution() {
    for specifier in [
        "ruff@1",
        "crate:ruff@1",
        "pypi:",
        "pypi:@1",
        "pypi:../evil@1",
        "pypi:a b@1",
        "pypi:a/b@1",
        "pypi:mkdocs[material]@1",
        "pypi:-ruff",
    ] {
        assert_eq!(PypiToolRequest::parse(specifier), None, "{specifier}");
    }
}

#[test]
fn a_selector_may_give_the_distribution_an_alias() {
    assert_eq!(
        PypiToolRequest::from_selector("pypi:ruff@0.8.4"),
        Some((None, PypiToolRequest { name: "ruff", specifiers: "0.8.4" })),
    );
    assert_eq!(
        PypiToolRequest::from_selector("lint@pypi:ruff"),
        Some((Some("lint"), PypiToolRequest { name: "ruff", specifiers: "" })),
    );
    assert_eq!(PypiToolRequest::from_selector("@pypi:ruff"), None);
    assert_eq!(PypiToolRequest::from_selector("ruff@0.8.4"), None);
}

#[test]
fn every_spelling_of_a_name_normalizes_to_one() {
    let request = PypiToolRequest::parse("pypi:Zope.Interface").unwrap();
    assert_eq!(request.normalized_name(), "zope-interface");
}

#[test]
fn a_bare_version_selects_that_release_alone() {
    assert!(pypi_specifiers_admit("0.8.4", "0.8.4"));
    assert!(!pypi_specifiers_admit("0.8.4", "0.8.5"));
    assert!(pypi_specifiers_admit(">=4,<5", "4.2.0"));
    assert!(!pypi_specifiers_admit(">=4,<5", "5.0.0"));
    assert!(pypi_specifiers_admit("", "1.0"));
    assert!(!pypi_specifiers_admit(">=1", "not a version"));
    assert!(pypi_version_specifiers("^1.0").is_err());
}
