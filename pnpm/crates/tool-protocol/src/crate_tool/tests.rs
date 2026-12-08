use super::CrateToolRequest;
use pretty_assertions::assert_eq;

#[test]
fn a_crate_is_named_before_its_requirement() {
    assert_eq!(
        CrateToolRequest::parse("crate:cargo-nextest@^0.9"),
        Some(CrateToolRequest { name: "cargo-nextest", requirement: "^0.9" }),
    );
    assert_eq!(
        CrateToolRequest::parse("crate:dylint_link"),
        Some(CrateToolRequest { name: "dylint_link", requirement: "" }),
    );
    assert_eq!(
        CrateToolRequest::parse("crate:serde@>=1.0, <2"),
        Some(CrateToolRequest { name: "serde", requirement: ">=1.0, <2" }),
    );
}

#[test]
fn any_other_specifier_names_no_crate() {
    for specifier in [
        "cargo-nextest@1",
        "aqua:nextest-rs/nextest@1",
        "crate:",
        "crate:@1",
        "crate:1password@1",
        "crate:../evil@1",
        "crate:a b@1",
        "crate:a/b@1",
    ] {
        assert_eq!(CrateToolRequest::parse(specifier), None, "{specifier}");
    }
    assert_eq!(CrateToolRequest::parse(&format!("crate:{}", "a".repeat(65))), None);
}

#[test]
fn the_locked_version_names_the_crate() {
    let request = CrateToolRequest::parse("crate:cargo-nextest@0.9").unwrap();
    assert_eq!(request.locked_version("0.9.100"), "cargo-nextest@0.9.100");
    assert_eq!(request.with_requirement("^0.9.100"), "crate:cargo-nextest@^0.9.100");
}
