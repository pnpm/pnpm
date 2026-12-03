use super::{
    RegistryToolRequest,
    ToolSource,
};
use pretty_assertions::assert_eq;

#[test]
fn a_tool_is_named_before_its_selector() {
    assert_eq!(
        RegistryToolRequest::parse("aqua:jqlang/jq@^1.8.2"),
        Some(RegistryToolRequest {
            source: ToolSource::Aqua,
            name: "jqlang/jq",
            selector: "^1.8.2"
        }),
    );
    assert_eq!(
        RegistryToolRequest::parse("aqua:kubernetes/kubernetes/kubectl@1.31.2"),
        Some(RegistryToolRequest {
            source: ToolSource::Aqua,
            name: "kubernetes/kubernetes/kubectl",
            selector: "1.31.2"
        }),
    );
    assert_eq!(
        RegistryToolRequest::parse("aqua:cli/cli"),
        Some(RegistryToolRequest { source: ToolSource::Aqua, name: "cli/cli", selector: "" }),
    );
}

#[test]
fn any_other_specifier_names_no_tool() {
    for specifier in [
        "tool:jqlang/jq@1",
        "runtime:jqlang/jq@1",
        "aqua:jq@1",
        "npm:jqlang/jq@1",
        "jqlang/jq@1",
        "aqua:jqlang/@1",
        "aqua:/jq@1",
        "aqua:../jq@1",
        "aqua:jqlang/j q@1",
        "aqua:@jqlang/jq@1",
        "aqua:github:jqlang/jq@1",
    ] {
        assert_eq!(RegistryToolRequest::parse(specifier), None, "{specifier}");
    }
}

#[test]
fn a_selector_is_written_after_the_name() {
    let spec = RegistryToolRequest::parse("aqua:jqlang/jq@1").unwrap();
    assert_eq!(spec.with_selector("^1.8.2"), "aqua:jqlang/jq@^1.8.2");
}

#[test]
fn the_short_name_is_the_last_segment() {
    let short = |specifier| RegistryToolRequest::parse(specifier).unwrap().short_name();
    assert_eq!(short("aqua:jqlang/jq@1"), "jq");
    assert_eq!(short("aqua:kubernetes/kubernetes/kubectl"), "kubectl");
}

#[test]
fn a_selector_names_a_tool_with_or_without_an_alias() {
    let request = |name, selector| RegistryToolRequest { source: ToolSource::Aqua, name, selector };
    assert_eq!(
        RegistryToolRequest::from_selector("gh@aqua:cli/cli@2"),
        Some((Some("gh"), request("cli/cli", "2"))),
    );
    assert_eq!(
        RegistryToolRequest::from_selector("aqua:jqlang/jq@1.8"),
        Some((None, request("jqlang/jq", "1.8"))),
    );
    assert_eq!(
        RegistryToolRequest::from_selector("@scope/tool@aqua:cli/cli"),
        Some((Some("@scope/tool"), request("cli/cli", ""))),
    );
    for selector in
        ["node@tool:24", "gh@tool:cli/cli", "jq@aqua:1.8", "jq", "user/repo", "gh@npm:cli@2"]
    {
        assert_eq!(RegistryToolRequest::from_selector(selector), None, "{selector}");
    }
}

#[test]
fn the_locked_version_names_the_tool_before_its_version() {
    let request = RegistryToolRequest::parse("aqua:jqlang/jq@^1").unwrap();
    assert_eq!(request.locked_version("1.8.2"), "jqlang/jq@1.8.2");
}

#[test]
fn a_github_release_tool_names_one_repository() {
    let request =
        |name, selector| RegistryToolRequest { source: ToolSource::GitHubRelease, name, selector };
    assert_eq!(
        RegistryToolRequest::parse("gh-release:mitsuhiko/insta@^1.43"),
        Some(request("mitsuhiko/insta", "^1.43")),
    );
    assert_eq!(
        RegistryToolRequest::from_selector("cargo-insta@gh-release:mitsuhiko/insta"),
        Some((Some("cargo-insta"), request("mitsuhiko/insta", ""))),
    );
    for specifier in ["gh-release:insta@1", "gh-release:a/b/c@1", "gh-release:../insta@1"] {
        assert_eq!(RegistryToolRequest::parse(specifier), None, "{specifier}");
    }
    let spec = RegistryToolRequest::parse("gh-release:mitsuhiko/insta@1").unwrap();
    assert_eq!(spec.with_selector("^1.49.0"), "gh-release:mitsuhiko/insta@^1.49.0");
    assert_eq!(spec.locked_version("1.49.0"), "mitsuhiko/insta@1.49.0");
}
