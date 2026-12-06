use pnpm_resolving_resolver_base::VersionSelectorType;
use pretty_assertions::assert_eq;

use super::get_version_selector_type;

#[test]
fn classifies_exact_version_as_version() {
    assert_eq!(get_version_selector_type("1.0.0"), Some(VersionSelectorType::Version));
    assert_eq!(get_version_selector_type("1.2.3-beta.1"), Some(VersionSelectorType::Version));
}

#[test]
fn classifies_semver_range_as_range() {
    assert_eq!(get_version_selector_type("^1.0.0"), Some(VersionSelectorType::Range));
    assert_eq!(get_version_selector_type(">=1.0.0 <2.0.0"), Some(VersionSelectorType::Range));
    assert_eq!(get_version_selector_type("1.x"), Some(VersionSelectorType::Range));
}

/// A wildcard after a comparator's operator is a range, as it is in npm.
/// `node-semver` 2.2.0 panicked on `=*`, `~*` and `~0.x.0`, which aborted
/// `pnpm install` on a manifest that declared one, and rejected `^*`.
#[test]
fn classifies_wildcard_after_an_operator_as_range() {
    for spec in ["=*", "= *", "=x", "~*", "~>*", "~x.x", "~0.x.0", "^*", ">*", "<*"] {
        assert_eq!(
            get_version_selector_type(spec),
            Some(VersionSelectorType::Range),
            "for {spec:?}",
        );
    }
}

#[test]
fn classifies_url_safe_string_as_tag() {
    assert_eq!(get_version_selector_type("latest"), Some(VersionSelectorType::Tag));
    assert_eq!(get_version_selector_type("next"), Some(VersionSelectorType::Tag));
    assert_eq!(get_version_selector_type("beta-rc.1"), Some(VersionSelectorType::Tag));
}

#[test]
fn classifies_any_version_range_as_range() {
    for spec in ["", " ", "||", "^1.0.0 || ", "latest || "] {
        assert_eq!(
            get_version_selector_type(spec),
            Some(VersionSelectorType::Range),
            "for {spec:?}",
        );
    }
}

#[test]
fn rejects_unknown_specs() {
    assert_eq!(get_version_selector_type("git+ssh://example.com/repo.git"), None);
    assert_eq!(get_version_selector_type("file:./local-path"), None);
    assert_eq!(get_version_selector_type("workspace:*"), None);
    assert_eq!(get_version_selector_type("npm:other@^1"), None);
}
