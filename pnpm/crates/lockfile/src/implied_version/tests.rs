use super::{
    catalog_implied_version,
    implied_version,
    workspace_name,
};

#[test]
fn parses_multibyte_utf8_npm_and_workspace_targets() {
    assert_eq!(catalog_implied_version("npm:ä@1.2.3"), Some("1.2.3"));
    assert_eq!(catalog_implied_version("npm:@ä/ü@1.2.3"), Some("1.2.3"));
    assert_eq!(catalog_implied_version("npm:ä"), None);
    assert_eq!(workspace_name("ä@^1.0.0"), Some("ä"));
    assert_eq!(workspace_name("@ä/ü@*"), Some("@ä/ü"));
    assert_eq!(workspace_name("^1.0.0"), None);
}

#[test]
fn only_an_exact_version_or_a_reference_with_a_scheme_implies_itself() {
    let implied = |specifier| implied_version("foo", specifier, |_, _| None, |_| None, |_| None);
    assert_eq!(implied("1.2.3").as_deref(), Some("1.2.3"));
    assert_eq!(implied("npm:bar@1.2.3").as_deref(), Some("bar@1.2.3"));
    assert_eq!(implied("link:../bar").as_deref(), Some("link:../bar"));
    assert_eq!(implied("file:../bar").as_deref(), Some("file:../bar"));
    let tarball = "https://example.com/foo-1.0.0.tgz";
    assert_eq!(implied(tarball).as_deref(), Some(tarball));
    for specifier in
        ["^1.0.0", "1.x", "*", "", "latest", "npm:bar", "npm:bar@^1.0.0", "npm:bar@next"]
    {
        assert_eq!(implied(specifier), None, "{specifier}");
        assert_eq!(catalog_implied_version(specifier), None, "{specifier}");
    }
    assert_eq!(catalog_implied_version("1.2.3"), Some("1.2.3"));
    assert_eq!(catalog_implied_version(tarball), Some(tarball));
}
