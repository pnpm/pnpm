use super::RegistryToolRequest;
use pretty_assertions::assert_eq;

#[test]
fn a_registry_tool_is_named_before_its_selector() {
    assert_eq!(
        RegistryToolRequest::parse("tool:jqlang/jq@^1.8.2"),
        Some(RegistryToolRequest { name: "jqlang/jq", selector: "^1.8.2" }),
    );
    assert_eq!(
        RegistryToolRequest::parse("runtime:kubernetes/kubernetes/kubectl@1.31.2"),
        Some(RegistryToolRequest { name: "kubernetes/kubernetes/kubectl", selector: "1.31.2" }),
    );
    assert_eq!(
        RegistryToolRequest::parse("tool:cli/cli"),
        Some(RegistryToolRequest { name: "cli/cli", selector: "" }),
    );
}

#[test]
fn any_other_specifier_names_no_registry_tool() {
    for specifier in [
        "tool:24",
        "tool:^1.8.2",
        "runtime:latest",
        "npm:jqlang/jq@1",
        "jqlang/jq@1",
        "tool:jqlang/@1",
        "tool:/jq@1",
        "tool:../jq@1",
        "tool:jqlang/j q@1",
        "tool:@jqlang/jq@1",
    ] {
        assert_eq!(RegistryToolRequest::parse(specifier), None, "{specifier}");
    }
}

#[test]
fn a_selector_is_written_after_the_name() {
    let spec = RegistryToolRequest::parse("tool:jqlang/jq@1").unwrap();
    assert_eq!(spec.with_selector("^1.8.2"), "tool:jqlang/jq@^1.8.2");
}

#[test]
fn the_short_name_is_the_last_segment() {
    let short = |specifier| RegistryToolRequest::parse(specifier).unwrap().short_name();
    assert_eq!(short("tool:jqlang/jq@1"), "jq");
    assert_eq!(short("tool:kubernetes/kubernetes/kubectl"), "kubectl");
}

#[test]
fn a_selector_names_a_registry_tool_with_or_without_an_alias() {
    let request = |name, selector| RegistryToolRequest { name, selector };
    assert_eq!(
        RegistryToolRequest::from_selector("gh@tool:cli/cli@2"),
        Some((Some("gh"), request("cli/cli", "2"))),
    );
    assert_eq!(
        RegistryToolRequest::from_selector("tool:jqlang/jq@1.8"),
        Some((None, request("jqlang/jq", "1.8"))),
    );
    assert_eq!(
        RegistryToolRequest::from_selector("@scope/tool@runtime:cli/cli"),
        Some((Some("@scope/tool"), request("cli/cli", ""))),
    );
    for selector in ["node@tool:24", "jq@tool:1.8", "jq", "jq@1.8", "user/repo", "gh@npm:cli@2"] {
        assert_eq!(RegistryToolRequest::from_selector(selector), None, "{selector}");
    }
}

#[test]
fn a_dependency_named_after_a_built_in_tool_is_never_a_registry_tool() {
    for selector in ["node@tool:rc/24.1.0", "node@runtime:nightly/25", "bun@tool:canary/1"] {
        assert_eq!(RegistryToolRequest::from_selector(selector), None, "{selector}");
    }
    assert_eq!(RegistryToolRequest::of_dependency("node", "tool:rc/24.1.0"), None);
    assert_eq!(
        RegistryToolRequest::of_dependency("rc", "tool:rc/24.1.0"),
        Some(RegistryToolRequest { name: "rc/24.1.0", selector: "" }),
    );
}

#[test]
fn the_package_name_has_no_slash_and_no_scope() {
    let name = |specifier| RegistryToolRequest::parse(specifier).unwrap().package_name();
    assert_eq!(name("tool:jqlang/jq@1"), "jqlang~jq");
    assert_eq!(name("tool:kubernetes/kubernetes/kubectl"), "kubernetes~kubernetes~kubectl");
}
