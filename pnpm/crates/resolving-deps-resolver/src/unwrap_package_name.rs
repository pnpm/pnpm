use pnpm_resolving_resolver_base::is_valid_semver_range;

/// The target name and selector of an `npm:` alias. An `npm:` body that is a
/// semver range keeps the declared name, as `npm:^1.0.0` does. An alias
/// without a selector uses `*`. Other specifiers keep the declared name and
/// selector.
pub(crate) fn unwrap_package_name<'a>(
    alias: &'a str,
    bare_specifier: &'a str,
) -> (&'a str, &'a str) {
    let Some(rest) = bare_specifier.strip_prefix("npm:") else {
        return (alias, bare_specifier);
    };
    if !alias.is_empty() && !rest.is_empty() && is_valid_semver_range(rest) {
        return (alias, rest);
    }
    match rest.rfind('@') {
        None | Some(0) => (rest, "*"),
        Some(index) => (&rest[..index], &rest[index + 1..]),
    }
}

#[cfg(test)]
mod tests {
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
}
