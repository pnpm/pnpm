use super::unwrap_package_name;

#[test]
fn aliasless_npm_range_keeps_the_alias_and_range() {
    for range in ["^1.0.0", ">=1.0.0 <2.0.0", "1.2.3"] {
        assert_eq!(unwrap_package_name("myfoo", &format!("npm:{range}")), ("myfoo", range),);
    }
}

#[test]
fn explicit_npm_alias_keeps_its_forms() {
    assert_eq!(unwrap_package_name("myfoo", "npm:other@^1.0.0"), ("other", "^1.0.0"));
    assert_eq!(unwrap_package_name("myfoo", "npm:@scope/other@^1.0.0"), ("@scope/other", "^1.0.0"),);
    assert_eq!(unwrap_package_name("myfoo", "npm:other"), ("other", "*"));
    assert_eq!(unwrap_package_name("myfoo", "npm:@scope/other"), ("@scope/other", "*"));
    assert_eq!(unwrap_package_name("myfoo", "^1.0.0"), ("myfoo", "^1.0.0"));
}
