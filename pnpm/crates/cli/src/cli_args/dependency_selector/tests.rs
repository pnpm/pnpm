use crate::cli_args::dependency_selector::{
    DependencyGroupSelector,
    DependencySelector,
    SplitSelector,
    protect_dependency_delimiter,
    split_dependency_selector,
};

fn split(raw: &str) -> SplitSelector<'_> {
    split_dependency_selector(raw).expect("valid selector")
}

fn selector<'raw>(
    project: &'raw str,
    name_pattern: Option<&str>,
    group: Option<DependencyGroupSelector>,
) -> SplitSelector<'raw> {
    SplitSelector {
        project,
        dependencies: Some(DependencySelector {
            name_pattern: name_pattern.map(str::to_string),
            group,
        }),
    }
}

#[test]
fn a_selector_without_a_dependency_part_is_left_whole() {
    for raw in [
        "app",
        "app...",
        "{./packages/app}",
        "{./packages/a>b}",
        "[origin/a>b]",
        "!app",
        "[origin/main]",
    ] {
        assert_eq!(split(raw), SplitSelector { project: raw, dependencies: None });
    }
}

#[test]
fn a_dependency_is_selected_by_name() {
    assert_eq!(split("app>eslint"), selector("app", Some("eslint"), None));
    assert_eq!(split("@scope/app>@types/*"), selector("@scope/app", Some("@types/*"), None));
    assert_eq!(split(".>vale"), selector(".", Some("vale"), None));
    assert_eq!(split("{./tools}...>vale"), selector("{./tools}...", Some("vale"), None));
    assert_eq!(split("{./packages/a>b}>vale"), selector("{./packages/a>b}", Some("vale"), None));
}

#[test]
fn a_dependency_is_selected_by_group() {
    assert_eq!(split("app>:prod"), selector("app", None, Some(DependencyGroupSelector::Prod)));
    assert_eq!(split("app>:dev"), selector("app", None, Some(DependencyGroupSelector::Dev)));
    assert_eq!(
        split("app>:optional"),
        selector("app", None, Some(DependencyGroupSelector::Optional)),
    );
    assert_eq!(split("app>*:dev"), selector("app", Some("*"), Some(DependencyGroupSelector::Dev)));
    assert_eq!(
        split("app>@types/*:dev"),
        selector("app", Some("@types/*"), Some(DependencyGroupSelector::Dev)),
    );
}

#[test]
fn an_invalid_dependency_part_is_rejected() {
    for raw in ["app>", ">eslint", "!app>eslint", "app>eslint@9", "app>a>b", "app>:peer"] {
        assert!(split_dependency_selector(raw).is_err(), "{raw} should be rejected");
    }
}

#[test]
fn a_directory_with_a_delimiter_is_enclosed() {
    assert_eq!(protect_dependency_delimiter("./packages/app"), "./packages/app");
    assert_eq!(protect_dependency_delimiter("./packages/a>b"), "{./packages/a>b}");
    assert_eq!(protect_dependency_delimiter("./packages/a>b..."), "{./packages/a>b}...");
    assert_eq!(protect_dependency_delimiter("{./packages/a>b}"), "{./packages/a>b}");
    assert_eq!(protect_dependency_delimiter("!./packages/a>b/other"), "!{./packages/a>b/other}");
    assert_eq!(protect_dependency_delimiter("!...^./packages/a>b"), "!...^{./packages/a>b}");
    assert_eq!(
        split("!{./packages/a>b/other}"),
        SplitSelector { project: "!{./packages/a>b/other}", dependencies: None },
    );
    let recorded = format!("{}>vale", protect_dependency_delimiter("./packages/a>b"));
    assert_eq!(split(&recorded), selector("{./packages/a>b}", Some("vale"), None));
}
