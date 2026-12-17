use super::{
    AddRequest,
    PackageSpecifierPlan,
};
use pretty_assertions::assert_eq;

#[test]
fn a_crate_stays_in_its_place_among_the_npm_packages() {
    let plan = PackageSpecifierPlan::parse_as_tools([
        "aqua:jqlang/jq".into(),
        "crate:fake-tool@0.9".into(),
        "fake-tool@crate:fake-tool@0.10".into(),
        "pkg:cargo/other-tool@1.2.3".into(),
    ])
    .unwrap();
    dbg!(&plan);

    let selectors: Vec<&str> = plan.node_packages
        .iter()
        .map(AddRequest::selector)
        .collect();
    assert_eq!(
        selectors,
        [
            "aqua:jqlang/jq",
            "crate:fake-tool@0.9",
            "fake-tool@crate:fake-tool@0.10",
            "crate:other-tool@=1.2.3",
        ],
    );
    assert!(plan.ecosystem_packages.is_empty());
}

#[test]
fn a_python_distribution_stays_in_its_place_among_the_npm_packages() {
    let plan = PackageSpecifierPlan::parse_as_tools([
        "pypi:Fake_Tool".into(),
        "pypi:fake-tool@1.0".into(),
        "pypi:fake-tool>=1,<2".into(),
        "lint@pypi:fake-tool@>=1".into(),
        "pkg:pypi/other-tool@1.2.3".into(),
    ])
    .unwrap();
    dbg!(&plan);

    let selectors: Vec<&str> = plan.node_packages
        .iter()
        .map(AddRequest::selector)
        .collect();
    assert_eq!(
        selectors,
        [
            "pypi:fake-tool",
            "pypi:fake-tool@==1.0",
            "pypi:fake-tool@>=1, <2",
            "lint@pypi:fake-tool@>=1",
            "pypi:other-tool@==1.2.3",
        ],
    );
    assert!(plan.ecosystem_packages.is_empty());
}

#[test]
fn a_requirement_that_is_more_than_a_name_and_a_version_names_no_tool() {
    for selector in [
        "pypi:fake-tool[extra]",
        "pypi:fake-tool; python_version < '3.12'",
        "pypi:fake-tool @ https://example.test/fake_tool-1.0-py3-none-any.whl",
    ] {
        let error = PackageSpecifierPlan::parse_as_tools([selector.into()]).unwrap_err();
        assert!(error.to_string().contains("--save-tool adds a Python distribution"), "{error}");
    }
}
