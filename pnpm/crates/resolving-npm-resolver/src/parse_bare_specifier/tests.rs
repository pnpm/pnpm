use std::collections::HashSet;

use pnpm_resolving_jsr_specifier_parser::ParseJsrSpecifierError;

use crate::{
    parse_bare_specifier::{
        ParseNamedRegistrySpecifierError,
        parse_bare_specifier,
        parse_jsr_specifier_to_registry_package_spec,
        parse_named_registry_specifier_to_registry_package_spec,
    },
    pick_package_from_meta::{
        RegistryPackageSpecType,
        RegistryRevisionSelector,
    },
};

const DEFAULT_TAG: &str = "latest";
const REGISTRY: &str = "https://registry.npmjs.org/";

#[test]
fn version_selector_classified_as_version() {
    let spec = parse_bare_specifier("1.0.0", Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "foo");
    assert_eq!(spec.fetch_spec, "1.0.0");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Version);
}

#[test]
fn version_selector_drops_build_metadata() {
    // pnpm/pnpm#14096: `@parcel/codeframe` is published as
    // `2.0.0-canary.1718`, but dependents declare it as
    // `2.0.0-canary.1718+d8408010f`.
    for (selector, expected) in
        [("1.0.0+build1", "1.0.0"), ("1.0.0-canary.1+build1", "1.0.0-canary.1")]
    {
        let spec = parse_bare_specifier(selector, Some("foo"), DEFAULT_TAG, REGISTRY)
            .unwrap_or_else(|| panic!("expected a spec for {selector:?}"));
        assert_eq!(spec.fetch_spec, expected, "for {selector:?}");
        assert_eq!(spec.spec_type, RegistryPackageSpecType::Version, "for {selector:?}");
    }
}

#[test]
fn version_selector_extracts_registry_revision() {
    for (selector, revision) in [("1.0.0+r0", 0), ("1.0.0+r42", 42)] {
        let spec = parse_bare_specifier(selector, Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
        assert_eq!(spec.fetch_spec, "1.0.0");
        assert_eq!(spec.revision, Some(RegistryRevisionSelector::Valid(revision)));
    }
}

#[test]
fn unrelated_build_metadata_is_not_a_registry_revision() {
    for selector in ["1.0.0+build1", "1.0.0+r1.extra", "1.0.0+rx"] {
        let spec = parse_bare_specifier(selector, Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
        assert_eq!(spec.revision, None, "for {selector:?}");
    }
}

#[test]
fn noncanonical_registry_revision_is_retained_as_invalid() {
    for selector in ["1.0.0+r01", "1.0.0+r9007199254740992"] {
        let spec = parse_bare_specifier(selector, Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
        assert_eq!(
            spec.revision,
            Some(RegistryRevisionSelector::Invalid(selector.to_string())),
            "for {selector:?}",
        );
    }
}

#[test]
fn range_selector_classified_as_range() {
    let spec = parse_bare_specifier("^1.0.0", Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "foo");
    assert_eq!(spec.fetch_spec, "^1.0.0");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Range);
}

/// A wildcard after a comparator's operator is a range, as it is in npm.
/// `node-semver` 2.2.0 panicked on `=*`, `~*` and `~0.x.0`, which aborted
/// `pnpm add foo@=*` before any request, and rejected `^*`.
#[test]
fn wildcard_after_an_operator_classified_as_range() {
    for selector in ["=*", "= *", "=x", "~*", "~>*", "~x.x", "~0.x.0", "^*", ">*", "<*"] {
        let spec = parse_bare_specifier(selector, Some("foo"), DEFAULT_TAG, REGISTRY)
            .unwrap_or_else(|| panic!("expected a spec for {selector:?}"));
        assert_eq!(spec.name, "foo", "for {selector:?}");
        assert_eq!(spec.fetch_spec, selector, "for {selector:?}");
        assert_eq!(spec.spec_type, RegistryPackageSpecType::Range, "for {selector:?}");
    }
}

#[test]
fn tag_selector_classified_as_tag() {
    let spec = parse_bare_specifier("latest", Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "foo");
    assert_eq!(spec.fetch_spec, "latest");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Tag);
}

#[test]
fn no_alias_no_npm_prefix_declines() {
    assert!(parse_bare_specifier("^1.0.0", None, DEFAULT_TAG, REGISTRY).is_none());
}

#[test]
fn empty_selector_classified_as_any_version_range() {
    // pnpm/pnpm#13673: `js-xlsx@0.8.22` declares `"adler-32": ""`.
    let spec = parse_bare_specifier("", Some("adler-32"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "adler-32");
    assert_eq!(spec.fetch_spec, "*");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Range);
}

#[test]
fn blank_selector_classified_as_any_version_range() {
    let spec = parse_bare_specifier("   ", Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.fetch_spec, "*");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Range);
}

#[test]
fn union_with_empty_member_classified_as_any_version_range() {
    let spec = parse_bare_specifier("^1.0.0 || ", Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.fetch_spec, "*");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Range);
}

#[test]
fn union_with_unparsable_member_still_classifies_as_any_version_range() {
    for selector in ["latest || ", "|| latest", "garbage ||"] {
        let spec = parse_bare_specifier(selector, Some("foo"), DEFAULT_TAG, REGISTRY)
            .unwrap_or_else(|| panic!("expected a spec for {selector:?}"));
        assert_eq!(spec.fetch_spec, "*", "for {selector:?}");
        assert_eq!(spec.spec_type, RegistryPackageSpecType::Range, "for {selector:?}");
    }
}

#[test]
fn npm_alias_keeps_its_inner_name_when_the_union_does_not_parse_strictly() {
    let spec = parse_bare_specifier("npm:bar@^5 || ", Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "bar");
    assert_eq!(spec.fetch_spec, "*");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Range);
}

#[test]
fn npm_alias_with_empty_selector_uses_outer_alias_as_name() {
    let spec = parse_bare_specifier("npm:", Some("is-positive"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "is-positive");
    assert_eq!(spec.fetch_spec, "*");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Range);
}

#[test]
fn npm_alias_with_range_uses_outer_alias_as_name() {
    let spec =
        parse_bare_specifier("npm:^1.0.0", Some("is-positive"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "is-positive");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Range);
}

#[test]
fn npm_alias_with_exact_version_uses_outer_alias_as_name() {
    let spec = parse_bare_specifier("npm:1.0.0", Some("@acme/foo"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "@acme/foo");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Version);
    assert_eq!(spec.fetch_spec, "1.0.0");
}

#[test]
fn npm_alias_with_inner_name_and_range() {
    let spec =
        parse_bare_specifier("npm:lodash@^4.0.0", Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "lodash");
    assert_eq!(spec.fetch_spec, "^4.0.0");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Range);
}

#[test]
fn npm_alias_with_inner_scoped_name_and_range() {
    let spec =
        parse_bare_specifier("npm:@scope/foo@^1.0.0", Some("foo"), DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "@scope/foo");
    assert_eq!(spec.fetch_spec, "^1.0.0");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Range);
}

#[test]
fn npm_alias_with_space_separated_comparators_keeps_inner_name() {
    for (specifier, expected_name, expected_range) in [
        ("npm:bar@>=7.0.0 <8.0.0", "bar", ">=7.0.0 <8.0.0"),
        ("npm:@scope/foo@>=1.0.0 <2.0.0", "@scope/foo", ">=1.0.0 <2.0.0"),
        ("npm:bar@6.0.0 - 8.0.0", "bar", "6.0.0 - 8.0.0"),
    ] {
        let spec = parse_bare_specifier(specifier, Some("foo"), DEFAULT_TAG, REGISTRY)
            .unwrap_or_else(|| panic!("expected a spec for {specifier:?}"));
        assert_eq!(spec.name, expected_name, "for {specifier:?}");
        assert_eq!(spec.fetch_spec, expected_range, "for {specifier:?}");
        assert_eq!(spec.spec_type, RegistryPackageSpecType::Range, "for {specifier:?}");
    }
}

#[test]
fn npm_alias_unversioned_falls_back_to_default_tag() {
    let spec = parse_bare_specifier("npm:is-positive", None, DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "is-positive");
    assert_eq!(spec.fetch_spec, "latest");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Tag);

    let overflow_spec =
        parse_bare_specifier("npm:9007199254740991.0.0", Some("foo"), DEFAULT_TAG, REGISTRY)
            .unwrap();
    assert_eq!(overflow_spec.name, "9007199254740991.0.0");
    assert_eq!(overflow_spec.fetch_spec, "latest");
    assert_eq!(overflow_spec.spec_type, RegistryPackageSpecType::Tag);
}

#[test]
fn npm_alias_scoped_unversioned_falls_back_to_default_tag() {
    let spec = parse_bare_specifier("npm:@scope/foo", None, DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "@scope/foo");
    assert_eq!(spec.fetch_spec, "latest");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Tag);
}

#[test]
fn tarball_url_under_registry_is_parsed() {
    let url = "https://registry.npmjs.org/foo/-/foo-1.0.0.tgz";
    let spec = parse_bare_specifier(url, None, DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "foo");
    assert_eq!(spec.fetch_spec, "1.0.0");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Version);
    assert_eq!(spec.normalized_bare_specifier.as_deref(), Some(url));
}

#[test]
fn tarball_url_for_scoped_package_decodes_path() {
    let url = "https://registry.npmjs.org/@scope/foo/-/foo-1.0.0.tgz";
    let spec = parse_bare_specifier(url, None, DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "@scope/foo");
    assert_eq!(spec.fetch_spec, "1.0.0");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Version);
}

#[test]
fn tarball_url_under_registry_with_path_is_parsed() {
    let registry = "https://example.com/artifactory/api/npm/npm-remote/";
    let url = "https://example.com/artifactory/api/npm/npm-remote/foo/-/foo-1.0.0.tgz";
    let spec = parse_bare_specifier(url, None, DEFAULT_TAG, registry).unwrap();
    assert_eq!(spec.name, "foo");
    assert_eq!(spec.fetch_spec, "1.0.0");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Version);
    assert_eq!(spec.normalized_bare_specifier.as_deref(), Some(url));
}

#[test]
fn scoped_tarball_url_under_registry_with_path_is_parsed() {
    let registry = "https://example.com/npm/";
    let url = "https://example.com/npm/@scope/foo/-/foo-1.0.0.tgz";
    let spec = parse_bare_specifier(url, None, DEFAULT_TAG, registry).unwrap();
    assert_eq!(spec.name, "@scope/foo");
    assert_eq!(spec.fetch_spec, "1.0.0");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Version);
}

#[test]
fn tarball_url_in_sibling_of_registry_path_declines() {
    let registry = "https://example.com/npm";
    let url = "https://example.com/npm-other/foo/-/foo-1.0.0.tgz";
    assert!(parse_bare_specifier(url, None, DEFAULT_TAG, registry).is_none());
}

#[test]
fn tarball_url_with_malformed_escape_declines() {
    for url in [
        "https://registry.npmjs.org/foo%ZZ/-/foo%ZZ-1.0.0.tgz",
        "https://registry.npmjs.org/foo%FF/-/foo%FF-1.0.0.tgz",
    ] {
        assert!(parse_bare_specifier(url, None, DEFAULT_TAG, REGISTRY).is_none(), "{url}");
    }
}

#[test]
fn unrelated_url_declines() {
    let url = "https://example.com/foo/-/foo-1.0.0.tgz";
    assert!(parse_bare_specifier(url, None, DEFAULT_TAG, REGISTRY).is_none());
}

#[test]
fn tarball_url_with_mismatched_filename_declines() {
    // `<registry>/foo/-/bar-1.0.0.tgz` would be a registry-side bug
    // (or a typo'd URL); the parser must not silently map it to a
    // confused `(name, version)` pair just because the length math
    // works out. Anchor on the scopeless-name prefix.
    let url = "https://registry.npmjs.org/foo/-/bar-1.0.0.tgz";
    assert!(parse_bare_specifier(url, None, DEFAULT_TAG, REGISTRY).is_none());
}

#[test]
fn git_protocol_specifier_declines() {
    assert!(
        parse_bare_specifier(
            "git+ssh://git@github.com/owner/repo",
            Some("foo"),
            DEFAULT_TAG,
            REGISTRY,
        )
        .is_none(),
    );
}

#[test]
fn workspace_protocol_specifier_declines() {
    assert!(parse_bare_specifier("workspace:*", Some("foo"), DEFAULT_TAG, REGISTRY).is_none());
}

/// pnpm/pnpm#14817: a lenient range parse drops the protocol-prefixed
/// member of these unions and keeps the rest, so the npm resolver would
/// claim a `runtime:` union for the registry package of the same name.
#[test]
fn protocol_prefixed_range_union_declines() {
    for specifier in [
        "runtime:^22.18.0 || ^24.0.0",
        "runtime:^22||^24",
        "runtime:>=22.18.0 <25",
        "runtime:rc/^23.0.0 || ^24.0.0",
        "gh:^1.0.0 || ^2.0.0",
        "jsr:^1.0.0 || ^2.0.0",
        "foo/bar#semver:^1.0.0 || ^2.0.0",
    ] {
        let spec = parse_bare_specifier(specifier, Some("node"), DEFAULT_TAG, REGISTRY);
        assert!(spec.is_none(), "expected None for {specifier:?}, got {spec:?}");
    }
}

/// Merged peer ranges are joined with `||`, so a protocol in a later member
/// must not hide the npm members before it.
#[test]
fn range_union_with_a_later_protocol_member_keeps_its_npm_members() {
    assert!(
        parse_bare_specifier("^1.0.0 || workspace:^2.0.0", Some("foo"), DEFAULT_TAG, REGISTRY)
            .is_some(),
    );
}

#[test]
fn npm_prefix_without_alias_uses_bare_as_name_and_falls_back_to_default_tag() {
    // The parser doesn't validate the name; downstream consumers
    // surface the malformed name as ERR_PNPM_INVALID_PACKAGE_NAME from
    // pick_package's validator.
    let spec = parse_bare_specifier("npm:^1.0.0", None, DEFAULT_TAG, REGISTRY).unwrap();
    assert_eq!(spec.name, "^1.0.0");
    assert_eq!(spec.fetch_spec, "latest");
    assert_eq!(spec.spec_type, RegistryPackageSpecType::Tag);
}

#[test]
fn jsr_specifier_with_scope_name_and_range() {
    let spec = parse_jsr_specifier_to_registry_package_spec("jsr:@foo/bar@^1.0.0", None, "latest")
        .unwrap()
        .unwrap();
    assert_eq!(spec.spec.name, "@jsr/foo__bar");
    assert_eq!(spec.spec.fetch_spec, "^1.0.0");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Range);
    assert_eq!(spec.jsr_pkg_name, "@foo/bar");
}

#[test]
fn jsr_specifier_without_selector_falls_back_to_default_tag() {
    let spec = parse_jsr_specifier_to_registry_package_spec("jsr:@foo/bar", None, "latest")
        .unwrap()
        .unwrap();
    assert_eq!(spec.spec.name, "@jsr/foo__bar");
    assert_eq!(spec.spec.fetch_spec, "latest");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Tag);
    assert_eq!(spec.jsr_pkg_name, "@foo/bar");
}

#[test]
fn jsr_version_only_specifier_borrows_alias_for_jsr_pkg_name() {
    let spec =
        parse_jsr_specifier_to_registry_package_spec("jsr:^1.0.0", Some("@foo/bar"), "latest")
            .unwrap()
            .unwrap();
    assert_eq!(spec.spec.name, "@jsr/foo__bar");
    assert_eq!(spec.spec.fetch_spec, "^1.0.0");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Range);
    assert_eq!(spec.jsr_pkg_name, "@foo/bar");
}

#[test]
fn jsr_specifier_declines_for_non_jsr_input() {
    assert!(
        parse_jsr_specifier_to_registry_package_spec("npm:lodash@^4", None, "latest")
            .unwrap()
            .is_none(),
    );
    assert!(
        parse_jsr_specifier_to_registry_package_spec("^1.0.0", Some("foo"), "latest")
            .unwrap()
            .is_none(),
    );
}

#[test]
fn jsr_specifier_with_unscoped_name_errors() {
    let err = parse_jsr_specifier_to_registry_package_spec("jsr:foo@^1.0.0", None, "latest")
        .expect_err("unscoped JSR name must error");
    assert!(matches!(err, ParseJsrSpecifierError::MissingScope), "got {err:?}");
}

fn gh_aliases() -> HashSet<String> {
    let mut set = HashSet::new();
    set.insert("gh".to_string());
    set
}

fn aliases(names: &[&str]) -> HashSet<String> {
    names
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

#[test]
fn named_registry_returns_none_on_non_named_specifiers() {
    let gh = gh_aliases();
    for input in [
        "^1.0.0",
        "1.0.0",
        "latest",
        "npm:foo",
        "npm:@foo/bar",
        "jsr:@foo/bar",
        "catalog:",
        "workspace:*",
    ] {
        let result =
            parse_named_registry_specifier_to_registry_package_spec(input, &gh, None, "latest");
        assert!(matches!(result, Ok(None)), "expected None for {input:?}, got {result:?}");
    }
}

#[test]
fn named_registry_does_not_intercept_github_git_shorthand() {
    // `github:` belongs to hosted-git-info / npm-package-arg as a
    // GitHub git repository shortcut. Even if it shows up, it is not
    // in the built-in `gh` alias set.
    let gh = gh_aliases();
    for input in ["github:owner/repo", "github:owner/repo#main", "github:@acme/foo"] {
        let result =
            parse_named_registry_specifier_to_registry_package_spec(input, &gh, None, "latest");
        assert!(matches!(result, Ok(None)), "expected None for {input:?}, got {result:?}");
    }
}

#[test]
fn named_registry_with_scoped_alias_parses_version_selectors() {
    let gh = gh_aliases();
    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "gh:^1.0.0",
        &gh,
        Some("@acme/foo"),
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "@acme/foo");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Range);
    assert_eq!(spec.registry_name, "gh");

    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "gh:1.0.0",
        &gh,
        Some("@acme/foo"),
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "@acme/foo");
    assert_eq!(spec.spec.fetch_spec, "1.0.0");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Version);

    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "gh:latest",
        &gh,
        Some("@acme/foo"),
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "@acme/foo");
    assert_eq!(spec.spec.fetch_spec, "latest");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Tag);
}

#[test]
fn named_registry_with_any_version_body_uses_the_alias_as_name() {
    let gh = gh_aliases();
    for body in ["", "   ", "^1.0.0 || "] {
        let input = format!("gh:{body}");
        let spec = parse_named_registry_specifier_to_registry_package_spec(
            &input,
            &gh,
            Some("@acme/foo"),
            "latest",
        )
        .unwrap()
        .unwrap_or_else(|| panic!("expected a spec for {input:?}"));
        assert_eq!(spec.spec.name, "@acme/foo", "for {input:?}");
        assert_eq!(spec.spec.fetch_spec, "*", "for {input:?}");
        assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Range, "for {input:?}");
        assert_eq!(spec.registry_name, "gh", "for {input:?}");
    }
}

#[test]
fn named_registry_reads_a_strictly_invalid_union_as_a_package_name() {
    let gh = gh_aliases();
    for input in ["gh:latest || ", "gh:garbage ||"] {
        let err = parse_named_registry_specifier_to_registry_package_spec(
            input,
            &gh,
            Some("foo"),
            "latest",
        )
        .expect_err("a strictly invalid union is a malformed package name");
        assert!(
            matches!(err, ParseNamedRegistrySpecifierError::InvalidPackageName { .. }),
            "got {err:?} for {input:?}",
        );
    }
}

#[test]
fn named_registry_with_scoped_body_falls_back_to_default_tag() {
    let gh = gh_aliases();
    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "gh:@acme/foo",
        &gh,
        None,
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "@acme/foo");
    assert_eq!(spec.spec.fetch_spec, "latest");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Tag);
    assert_eq!(spec.registry_name, "gh");
}

#[test]
fn named_registry_with_scoped_body_and_selector() {
    let gh = gh_aliases();
    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "gh:@acme/foo@^1.0.0",
        &gh,
        None,
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "@acme/foo");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Range);

    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "gh:@acme/foo@1.0.0",
        &gh,
        None,
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.fetch_spec, "1.0.0");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Version);

    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "gh:@acme/foo@beta",
        &gh,
        None,
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.fetch_spec, "beta");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Tag);
}

#[test]
fn named_registry_preserves_scoped_name_no_jsr_style_rewrite() {
    // Named registries publish the package under its original name,
    // unlike JSR which remaps `@scope/name` to `@jsr/scope__name`.
    let gh = gh_aliases();
    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "gh:@acme/foo@1.0.0",
        &gh,
        None,
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "@acme/foo");
}

#[test]
fn named_registry_scope_without_name_errors() {
    let gh = gh_aliases();
    for input in ["gh:@acme@^1.0.0", "gh:@acme", "gh:@acme/"] {
        let err =
            parse_named_registry_specifier_to_registry_package_spec(input, &gh, None, "latest")
                .expect_err("scope without name must error");
        assert!(
            matches!(err, ParseNamedRegistrySpecifierError::InvalidPackageName { .. }),
            "got {err:?} for {input:?}",
        );
    }
}

#[test]
fn named_registry_empty_scope_errors() {
    let gh = gh_aliases();
    let err =
        parse_named_registry_specifier_to_registry_package_spec("gh:@/bar", &gh, None, "latest")
            .expect_err("empty scope must error");
    assert!(
        matches!(err, ParseNamedRegistrySpecifierError::InvalidPackageName { .. }),
        "got {err:?}",
    );
}

#[test]
fn named_registry_dot_segment_name_errors() {
    let gh = gh_aliases();
    for input in ["gh:.", "gh:..", "gh:@acme/.", "gh:@acme/.."] {
        let err =
            parse_named_registry_specifier_to_registry_package_spec(input, &gh, None, "latest")
                .expect_err("dot-segment names must error");
        assert!(
            matches!(err, ParseNamedRegistrySpecifierError::InvalidPackageName { .. }),
            "got {err:?} for {input:?}",
        );
    }
}

#[test]
fn named_registry_path_separators_in_name_error() {
    let gh = gh_aliases();
    for input in [
        "gh:@acme/../foo",
        "gh:@acme/foo/bar",
        r"gh:@acme/foo\bar",
        r"gh:@sco\pe/foo",
        "gh:foo/../bar",
        r"gh:foo\bar",
    ] {
        let err =
            parse_named_registry_specifier_to_registry_package_spec(input, &gh, None, "latest")
                .expect_err("path separators in the name must error");
        assert!(
            matches!(err, ParseNamedRegistrySpecifierError::InvalidPackageName { .. }),
            "got {err:?} for {input:?}",
        );
    }
}

#[test]
fn named_registry_version_only_no_alias_declines() {
    let gh = gh_aliases();
    let result =
        parse_named_registry_specifier_to_registry_package_spec("gh:^1.0.0", &gh, None, "latest");
    assert!(matches!(result, Ok(None)), "got {result:?}");
}

#[test]
fn named_registry_version_only_with_unscoped_alias() {
    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "work:^4.0.0",
        &aliases(&["work"]),
        Some("lodash"),
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "lodash");
    assert_eq!(spec.registry_name, "work");
}

#[test]
fn named_registry_unscoped_body_parses() {
    // Arbitrary named registries accept unscoped names, not just
    // GitHub Packages-style scopes.
    let aliases = aliases(&["work"]);
    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "work:lodash@^4.0.0",
        &aliases,
        None,
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "lodash");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Range);

    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "work:lodash",
        &aliases,
        None,
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "lodash");
    assert_eq!(spec.spec.fetch_spec, "latest");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Tag);
}

#[test]
fn named_registry_body_with_space_separated_comparators_keeps_inner_name() {
    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "gh:@acme/foo@>=1.0.0 <2.0.0",
        &gh_aliases(),
        Some("@other/bar"),
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "@acme/foo");
    assert_eq!(spec.spec.fetch_spec, ">=1.0.0 <2.0.0");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Range);

    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "work:lodash@>=4.0.0 <5.0.0",
        &aliases(&["work"]),
        Some("my-lodash"),
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "lodash");
    assert_eq!(spec.spec.fetch_spec, ">=4.0.0 <5.0.0");
    assert_eq!(spec.spec.spec_type, RegistryPackageSpecType::Range);
}

#[test]
fn named_registry_reports_matched_alias() {
    let spec = parse_named_registry_specifier_to_registry_package_spec(
        "work:@acme/foo@^1.0.0",
        &aliases(&["gh", "work"]),
        None,
        "latest",
    )
    .unwrap()
    .unwrap();
    assert_eq!(spec.spec.name, "@acme/foo");
    assert_eq!(spec.registry_name, "work");
}

#[test]
fn named_registry_unknown_alias_declines() {
    // Unrecognized prefixes must fall through so other resolvers
    // (git, npm, etc.) can try.
    let result = parse_named_registry_specifier_to_registry_package_spec(
        "work:@acme/foo",
        &gh_aliases(),
        None,
        "latest",
    );
    assert!(matches!(result, Ok(None)), "got {result:?}");
}

#[test]
fn named_registry_invalid_name_error_carries_user_alias() {
    let err = parse_named_registry_specifier_to_registry_package_spec(
        "work:@acme",
        &aliases(&["work"]),
        None,
        "latest",
    )
    .expect_err("scope without name must error");
    let message = err.to_string();
    assert!(message.contains("'work:'"), "expected message to mention 'work:', got {message:?}");
}
