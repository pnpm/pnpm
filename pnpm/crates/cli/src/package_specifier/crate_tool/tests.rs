use super::super::PackageSpecifierPlan;
use crate::cli_args::add::AddRequest;
use pretty_assertions::assert_eq;

#[test]
fn a_crate_stays_in_its_place_among_the_npm_packages() {
    let plan = PackageSpecifierPlan::parse_crates_as_tools([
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
