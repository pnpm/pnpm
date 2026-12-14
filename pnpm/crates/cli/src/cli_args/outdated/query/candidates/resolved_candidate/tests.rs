use super::registry_package_name;

#[test]
fn an_alias_resolves_to_the_package_the_registry_serves() {
    for (alias, bare_specifier, package_name) in [
        ("left", "^1.0.0", "left"),
        ("left", "npm:right@^1.0.0", "right"),
        ("left", "crate:ripgrep@*", "ripgrep"),
        ("left", "jsr:@scope/right@^1.0.0", "@jsr/scope__right"),
    ] {
        assert_eq!(
            registry_package_name(alias, bare_specifier),
            package_name,
            "{alias}: {bare_specifier}",
        );
    }
}
