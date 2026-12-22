use super::unwrap_package_name;

#[test]
fn splits_npm_specifiers() {
    for (specifier, expected) in [
        ("npm:^1.0.0", ("myfoo", "^1.0.0")),
        ("npm:1.2.0", ("myfoo", "1.2.0")),
        ("npm:other@^1.0.0", ("other", "^1.0.0")),
        ("npm:@scope/other@^1.0.0", ("@scope/other", "^1.0.0")),
        ("npm:other", ("other", "*")),
        ("npm:@scope/other", ("@scope/other", "*")),
        ("^1.0.0", ("myfoo", "^1.0.0")),
    ] {
        assert_eq!(unwrap_package_name("myfoo", specifier), expected, "{specifier}");
    }
}
