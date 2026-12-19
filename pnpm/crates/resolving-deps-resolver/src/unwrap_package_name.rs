use pnpm_resolving_resolver_base::is_valid_semver_range;

/// The target name and selector of an `npm:` alias. An alias without a
/// selector uses `*`. An `npm:` body that is a valid semver range keeps the
/// declared alias as the package name. Other specifiers keep the declared
/// name and selector.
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
mod tests;
