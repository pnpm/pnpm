use super::{
    CrateGroup,
    EcosystemPackageSpecifier,
    PackageSpecifierPlan,
    RegistryPackageSpecifier,
    RustupRequest,
    take_crate_groups,
};
use crate::cli_args::add::AddRequest;

/// The selectors a plan leaves for the npm add path, which is what every
/// assertion on them reads.
fn node_selectors(plan: &PackageSpecifierPlan) -> Vec<&str> {
    plan.node_packages
        .iter()
        .map(AddRequest::selector)
        .collect()
}

#[test]
fn partitions_node_and_cargo_specifiers() {
    let plan = PackageSpecifierPlan::parse([
        "lodash@4".into(),
        "crate:serde".into(),
        "crate:tokio@~1.43".into(),
    ])
    .unwrap();

    assert_eq!(node_selectors(&plan), ["lodash@4"]);
    assert_eq!(
        plan.ecosystem_packages,
        [
            EcosystemPackageSpecifier::Cargo(RegistryPackageSpecifier {
                name: "serde".to_string(),
                version_spec: None,
            }),
            EcosystemPackageSpecifier::Cargo(RegistryPackageSpecifier {
                name: "tokio".to_string(),
                version_spec: Some("~1.43".to_string()),
            }),
        ],
    );
}

#[test]
fn a_node_selector_keeps_the_allocation_the_command_line_gave_it() {
    let request = AddRequest::from("lodash@4");
    let allocation = request.selector().as_ptr();

    let plan = PackageSpecifierPlan::parse([request]).unwrap();

    assert_eq!(plan.node_packages[0].selector().as_ptr(), allocation);
}

#[test]
fn rejects_invalid_cargo_specifiers_before_manifest_initialization() {
    for specifier in
        ["crate:", "crate:serde@", "crate:bad/name", "crate:serde@workspace:*", "crate:serde@^"]
    {
        assert!(
            PackageSpecifierPlan::parse([specifier.into()]).is_err(),
            "{specifier} must be rejected",
        );
    }
}

#[test]
fn partitions_python_requirements_without_applying_node_or_cargo_semver() {
    let plan = PackageSpecifierPlan::parse([
        "npm-package@1".into(),
        "crate:serde@1".into(),
        "pypi:Some_Package[fast]@~=1.2".into(),
        "pypi:other@2.0rc1".into(),
    ])
    .unwrap();
    assert_eq!(node_selectors(&plan), ["npm-package@1"]);
    assert!(plan.has_cargo());
    assert!(plan.has_python());
    assert_eq!(
        plan.ecosystem_packages[1],
        EcosystemPackageSpecifier::Python("some-package[fast]~=1.2".into()),
    );
    assert_eq!(
        plan.ecosystem_packages[2],
        EcosystemPackageSpecifier::Python("other==2.0rc1".into()),
    );
    for specifier in [
        "pypi:",
        "pypi:alpha@",
        "pypi:alpha@ ; sys_platform == 'linux'",
        "pypi:alpha@^1.0",
        "pypi:alpha @ file:///tmp/a.whl",
        "pypi:alpha @ ftp://example.org/a.whl",
    ] {
        assert!(PackageSpecifierPlan::parse([specifier.into()]).is_err(), "{specifier}");
    }
    let unsupported = PackageSpecifierPlan::parse(["pypi:alpha @ file:///tmp/a.whl".into()])
        .expect_err("file:// direct wheel URL is rejected")
        .to_string();
    assert!(
        unsupported.contains("unsupported scheme in direct URL Python requirements"),
        "{unsupported}",
    );
}

#[test]
fn parses_python_pep508_direct_urls_extras_and_markers() {
    let cases = [
        (
            "pypi:six @ https://files.pythonhosted.org/packages/six-1.16.0-py2.py3-none-any.whl",
            "six @ https://files.pythonhosted.org/packages/six-1.16.0-py2.py3-none-any.whl",
        ),
        (
            "pypi:alpha@https://example.org/alpha-1.0-py3-none-any.whl",
            "alpha @ https://example.org/alpha-1.0-py3-none-any.whl",
        ),
        (
            "pypi:Some_Package[extra1, extra2] @ https://example.org/some_package-1.0-py3-none-any.whl#sha256=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef ; sys_platform == 'linux'",
            "some-package[extra1,extra2] @ https://example.org/some_package-1.0-py3-none-any.whl#sha256=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef ; sys_platform == 'linux'",
        ),
        (
            "pypi:fork @ git+https://example.org/repo.git@v1.0#subdirectory=pkg",
            "fork @ git+https://example.org/repo.git@v1.0#subdirectory=pkg",
        ),
        (
            "pypi:fork @ git+file:///tmp/repo@deadbeef ; sys_platform == 'linux'",
            "fork @ git+file:///tmp/repo@deadbeef ; sys_platform == 'linux'",
        ),
        ("pypi:six>=2.0 ; sys_platform == 'linux'", "six>=2.0 ; sys_platform == 'linux'"),
        (
            "pypi:six[extra]@1.16.0 ; sys_platform == 'linux'",
            "six[extra]==1.16.0 ; sys_platform == 'linux'",
        ),
        ("pypi:six@~=1.16 ; sys_platform == 'linux'", "six~=1.16 ; sys_platform == 'linux'"),
    ];
    for (input, expected) in cases {
        let plan = PackageSpecifierPlan::parse([input.into()]).expect(input);
        assert_eq!(
            plan.ecosystem_packages,
            [EcosystemPackageSpecifier::Python(expected.to_string())],
            "{input}",
        );
    }
}

#[test]
fn routes_purls_to_the_ecosystem_named_by_their_type() {
    let plan = PackageSpecifierPlan::parse([
        "pkg:npm/express@4.18.2".into(),
        "pkg:cargo/serde@1.0.188".into(),
        "pkg:pypi/requests@2.31.0".into(),
    ])
    .unwrap();

    assert_eq!(node_selectors(&plan), ["express@4.18.2"]);
    assert_eq!(
        plan.ecosystem_packages,
        [
            EcosystemPackageSpecifier::Cargo(RegistryPackageSpecifier {
                name: "serde".to_string(),
                version_spec: Some("=1.0.188".to_string()),
            }),
            EcosystemPackageSpecifier::Python("requests==2.31.0".to_string()),
        ],
    );
}

#[test]
fn a_versionless_purl_leaves_the_version_to_the_resolver() {
    let plan = PackageSpecifierPlan::parse([
        "pkg:npm/express".into(),
        "pkg:cargo/serde".into(),
        "pkg:pypi/requests".into(),
    ])
    .unwrap();

    assert_eq!(node_selectors(&plan), ["express"]);
    assert_eq!(
        plan.ecosystem_packages,
        [
            EcosystemPackageSpecifier::Cargo(RegistryPackageSpecifier {
                name: "serde".to_string(),
                version_spec: None,
            }),
            EcosystemPackageSpecifier::Python("requests".to_string()),
        ],
    );
}

#[test]
fn a_purl_namespace_becomes_an_npm_scope() {
    let plan = PackageSpecifierPlan::parse([
        "pkg:npm/%40babel/core@7.22.0".into(),
        "pkg:npm/@babel/traverse".into(),
        "pkg:npm/babel/types@7.22.0".into(),
    ])
    .unwrap();

    assert_eq!(
        node_selectors(&plan),
        ["@babel/core@7.22.0", "@babel/traverse", "@babel/types@7.22.0"],
    );
}

#[test]
fn a_pypi_purl_name_is_normalized_like_any_other_python_requirement() {
    let plan = PackageSpecifierPlan::parse(["pkg:pypi/Some_Package@1.2".into()]).unwrap();

    assert_eq!(
        plan.ecosystem_packages,
        [EcosystemPackageSpecifier::Python("some-package==1.2".to_string())],
    );
}

#[test]
fn rejects_purls_pnpm_cannot_add() {
    for (specifier, message) in [
        (
            "pkg:maven/org.apache.commons/io@1.3.4",
            "pkg:maven/org.apache.commons/io@1.3.4 has purl type `maven`, but pnpm can add only `npm`, `cargo`, and `pypi` packages",
        ),
        (
            "pkg:cargo/rust-lang/serde@1.0.188",
            "pkg:cargo/rust-lang/serde@1.0.188 has a purl namespace, which type `cargo` does not define",
        ),
        (
            "pkg:pypi/psf/requests@2.31.0",
            "pkg:pypi/psf/requests@2.31.0 has a purl namespace, which type `pypi` does not define",
        ),
        (
            "pkg:npm/%40babel/types/core",
            "pkg:npm/%40babel/types/core has a multi-segment purl namespace, but an npm scope is a single segment",
        ),
        ("pkg:cargo/serde@%5e", "pkg:cargo/serde@%5e does not carry a valid Cargo version"),
        ("pkg:cargo/serde@%5E1.0", "pkg:cargo/serde@%5E1.0 does not carry a valid Cargo version"),
        ("pkg:cargo/serde@*", "pkg:cargo/serde@* does not carry a valid Cargo version"),
        ("pkg:cargo/serde@1.0", "pkg:cargo/serde@1.0 does not carry a valid Cargo version"),
    ] {
        let message_received =
            PackageSpecifierPlan::parse([specifier.into()]).expect_err(specifier).to_string();
        assert_eq!(message_received, message, "{specifier}");
    }
}

/// A purl names a package in a registry, so the request it becomes says so,
/// and the add path installs it rather than reading it as the package
/// manager or the runtime that shares its name. The mark belongs to the
/// request rather than to its text, so the two spellings of one selector
/// keep their own meanings in one command.
#[test]
fn a_purl_marks_the_request_it_becomes_as_a_package_to_install() {
    let plan = PackageSpecifierPlan::parse([
        "node@22.0.0".into(),
        "pkg:npm/node@22.0.0".into(),
        "lodash@4".into(),
    ])
    .unwrap();

    assert_eq!(node_selectors(&plan), ["node@22.0.0", "node@22.0.0", "lodash@4"]);
    let may_name_a_tool: Vec<bool> = plan.node_packages
        .iter()
        .map(AddRequest::may_name_a_tool)
        .collect();
    assert_eq!(may_name_a_tool, [true, false, true]);
}

/// Each ecosystem's selector has a grammar a decoded component could reach
/// into: `name@spec` is an npm alias, and a PEP 508 requirement carries
/// extras and markers. Smuggling one in has to be rejected, not resolved.
#[test]
fn rejects_a_purl_whose_components_would_rewrite_the_selector() {
    for (specifier, message) in [
        ("pkg:npm/%2e%2e%2fescape", "pkg:npm/%2e%2e%2fescape has an invalid purl name"),
        (
            "pkg:npm/express%40npm%3Aevil",
            "pkg:npm/express%40npm%3Aevil does not name a valid npm package",
        ),
        // The decoded version spells `npm:evil@1.0.0`, a colon paired with
        // an at-sign, which is how a URL spells credentials. The message
        // stops at that colon rather than quote what follows it.
        (
            "pkg:npm/express@npm%3Aevil%401.0.0",
            "pkg:npm/express@npm does not carry a valid npm version",
        ),
        ("pkg:cargo/foo%401.0.0", "invalid Cargo package name in pkg:cargo/foo%401.0.0"),
        (
            "pkg:npm/%40babel%2Fcore@7.22.0",
            "pkg:npm/%40babel%2Fcore@7.22.0 has an invalid purl name",
        ),
        (
            "pkg:pypi/requests%5Bsecurity%5D@2.31.0",
            "pkg:pypi/requests%5Bsecurity%5D@2.31.0 does not name a valid PyPI project",
        ),
        (
            "pkg:pypi/requests@2.31.0%20%3B%20os_name%3D%3D%22nt%22",
            "pkg:pypi/requests@2.31.0%20%3B%20os_name%3D%3D%22nt%22 does not carry a valid PyPI version",
        ),
    ] {
        let message_received =
            PackageSpecifierPlan::parse([specifier.into()]).expect_err(specifier).to_string();
        assert_eq!(message_received, message, "{specifier}");
    }
}

/// A selector reaches a diagnostic from the command line, so a credential in
/// a qualifier and a control character anywhere have to be stripped on the
/// way out rather than printed back.
#[test]
fn a_rejected_selector_is_redacted_and_sanitized_before_it_is_printed() {
    let message = |specifier: &str| {
        PackageSpecifierPlan::parse([specifier.into()]).expect_err(specifier).to_string()
    };

    // Percent-encoding hides an authority from a check made on the raw
    // text, and encoding the `?` or `#` moves the value out of the
    // qualifier the message drops, into the name, version, or type. What
    // decoding leaves unreadable to that check, in turn, is anything put
    // between the scheme and its slashes: a space, a byte that is not
    // valid UTF-8, a malformed escape, a doubly encoded slash.
    for credentials in [
        message("pkg:npm/foo?repository_url=https://user:pass@example.test"),
        message("pkg:npm/foo?repository_url=https:%2F%2Fuser:pass%40example.test"),
        message("pkg:npm/foo?repository_url=https://user:pass%40example.test"),
        message("pkg:npm/foo#https:%2F%2Fuser:pass%40example.test"),
        message("pkg:npm/foo%3Frepository_url=https:%2F%2Fuser:pass%40example.test"),
        message("pkg:npm/foo%23https:%2F%2Fuser:pass%40example.test"),
        message("pkg:npm/foo@1.0.0%3Fx=https:%2F%2Fuser:pass%40example.test"),
        message("pkg:BAD%3Fhttps:%2F%2Fuser:pass%40example.test/foo"),
        message("crate:foo@https:%2F%2Fuser:pass%40example.test"),
        message("pkg:npm/foo@https:%FF%2F%2Fuser:pass%40example.test"),
        message("pkg:npm/foo@https:%20%2F%2Fuser:pass%40example.test"),
        message("pkg:npm/foo@https:%ZZ%2F%2Fuser:pass%40example.test"),
        message("pkg:npm/foo@https:%1F%20%2F%2Fuser:pass%40example.test"),
        message("pkg:npm/foo@https:%2F%252F%2Fuser:pass%40example.test"),
        message("pkg:npm/foo@https%3A%2F%2Fuser%3Apass%40example.test"),
        message("crate:foo@https:%20%2F%2Fuser:pass%40example.test"),
        message("pypi:foo @ ftp://user:pass@example.test/a.whl"),
        message("pypi:foo@https:%20%2F%2Fuser:pass%40example.test"),
        message("pypi:foo @ https://user:pass@example.test/a.whl"),
        message("pypi:foo @ https://user:pass@example.test:bad/a.whl"),
    ] {
        assert!(!credentials.contains("pass"), "{credentials}");
    }

    // A space inside the userinfo hides it from the scan too, where it
    // leaves a password that reads as two innocent words.
    assert_eq!(
        message("pkg:npm/foo@https:%2F%2Fuser:pa%20ss%40example.test"),
        "pkg:npm/foo@https does not carry a valid npm version",
    );

    // A selector with nothing to redact is still quoted as it was written,
    // so an encoded component is visible as the reason it was rejected.
    let encoded = message("pkg:npm/%40babel%2Fcore@7.22.0");
    assert!(encoded.contains("%40babel%2Fcore"), "{encoded}");

    let control = message("pkg:maven/foo\u{1b}[31m/bar@1");
    assert!(!control.contains('\u{1b}'), "{control:?}");

    // The rejected type is named alongside the selector, so it is a second
    // place the raw text reaches a message.
    let control_type = message("pkg:bad\u{1b}[31m/lodash");
    assert!(!control_type.contains('\u{1b}'), "{control_type:?}");
}

/// The rustup version a group asks for, inside whether it asks for rustup.
#[expect(
    clippy::option_option,
    reason = "tests tell a group without rustup from one asking for rustup at no version"
)]
fn rustup_version(group: &CrateGroup) -> Option<Option<&str>> {
    group.rustup.as_ref().map(RustupRequest::version)
}

#[test]
fn a_comma_groups_crates_with_the_rustup_they_run_with() {
    let requests = ["crate:cargo-tool@1,rustup@1.29.3", "crate:other", "eslint,prettier", "rustup"]
        .map(AddRequest::from)
        .to_vec();
    let (groups, others) = take_crate_groups(requests).unwrap();

    let names = |index: usize| {
        groups[index].crates
            .iter()
            .map(|specifier| specifier.name.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(0), ["cargo-tool"]);
    assert_eq!(rustup_version(&groups[0]), Some(Some("1.29.3")));
    assert_eq!(names(1), ["other"]);
    assert_eq!(rustup_version(&groups[1]), None);
    // Outside a group of crates, `rustup` is a package name.
    let others: Vec<_> = others
        .iter()
        .map(AddRequest::selector)
        .collect();
    assert_eq!(others, ["eslint,prettier", "rustup"]);

    let (groups, _) = take_crate_groups(vec!["rustup,pkg:cargo/cargo-tool".into()]).unwrap();
    assert_eq!(rustup_version(&groups[0]), Some(None));

    // A comma inside a version requirement does not end the crate.
    let bounded = vec!["crate:cargo-tool@>=1,<2,rustup,crate:other@>=3,<4".into()];
    let (groups, _) = take_crate_groups(bounded).unwrap();
    let requirements: Vec<_> = groups[0].crates
        .iter()
        .map(|specifier| specifier.version_spec.as_deref())
        .collect();
    assert_eq!(requirements, [Some(">=1,<2"), Some(">=3,<4")]);
    assert_eq!(rustup_version(&groups[0]), Some(None));

    for selector in
        ["crate:cargo-tool,eslint", "crate:cargo-tool,rustup@", "crate:cargo-tool,rustupx"]
    {
        assert!(take_crate_groups(vec![selector.into()]).is_err(), "{selector}");
    }
}
