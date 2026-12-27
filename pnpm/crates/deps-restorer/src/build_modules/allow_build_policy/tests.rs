use super::short_package_label;
use pretty_assertions::assert_eq;

#[test]
fn labels_registry_packages_with_their_name() {
    assert_eq!(short_package_label("foo@1.0.0"), "foo");
    assert_eq!(short_package_label("@pnpm/test-skills@2.3.4"), "@pnpm/test-skills");
    assert_eq!(short_package_label("foo@1.0.0(patch_hash=gCgOF5)"), "foo");
}

#[test]
fn labels_prerelease_and_pruned_registry_versions_the_same() {
    assert_eq!(short_package_label("foo@1.0.0-beta.1"), "foo");
    assert_eq!(short_package_label("foo@1.0.0(peer_x@1.0.0)"), "foo");
}

#[test]
fn keeps_a_bare_package_name() {
    assert_eq!(short_package_label("foo"), "foo");
    assert_eq!(short_package_label("@pnpm/test-skills"), "@pnpm/test-skills");
}

#[test]
fn tags_git_hosted_packages() {
    assert_eq!(
        short_package_label(
            "mattpocock-skills@https://codeload.github.com/mattpocock/skills/tar.gz/a496f551"
        ),
        "mattpocock-skills (git)",
    );
    assert_eq!(
        short_package_label("skills@git+https://github.com/user/skills.git#v1.0.0"),
        "skills (git)",
    );
    assert_eq!(
        short_package_label("skills@git+ssh://git@github.com/user/skills.git(a1b2c3)"),
        "skills (git)",
    );
}

#[test]
fn tags_url_tarball_packages() {
    assert_eq!(short_package_label("pkg@https://example.com/pkg/pkg-1.0.0.tgz"), "pkg (tarball)");
    assert_eq!(
        short_package_label("pkg@https://example.com/get/pkg-1.0.0.tar.gz?ref=main"),
        "pkg (tarball)",
    );
    assert_eq!(
        short_package_label("pkg@https://example.com/get/pkg/archive.tar.gz(peer_a@1.0.0)"),
        "pkg (tarball)",
    );
}

#[test]
fn tells_local_directories_and_tarballs_apart() {
    assert_eq!(short_package_label("pkg@file:../lib"), "pkg (local)");
    assert_eq!(short_package_label("pkg@file:./skipped/pkg.tgz"), "pkg (tarball)");
    assert_eq!(short_package_label("pkg@file:./skipped/pkg.tar.gz"), "pkg (tarball)");
    assert_eq!(short_package_label("pkg@link:../lib"), "pkg (local)");
}

#[test]
fn handles_multibyte_utf8_package_names() {
    assert_eq!(short_package_label("ä@1.0.0"), "ä");
    assert_eq!(short_package_label("@ä/ü@1.0.0"), "@ä/ü");
    assert_eq!(short_package_label("ä@https://example.invalid/a.tgz"), "ä (tarball)");
    assert_eq!(super::allow_build_key_from_ignored_build("ä@1.0.0"), "ä");
}

#[test]
fn a_crate_tool_is_approved_by_its_exact_key_only() {
    let approvals = |entries: &[(&str, bool)]| {
        let approvals = entries
            .iter()
            .map(|(key, allowed)| ((*key).to_string(), *allowed))
            .collect();
        super::AllowBuildPolicy::from_approvals(&approvals, false).unwrap()
    };
    let key = "fake-tool@crate:1.0.0";
    assert_eq!(approvals(&[(key, true)]).check(key), Some(true));
    assert_eq!(approvals(&[("fake-tool@crate:2.0.0", true)]).check(key), None);
    // An approval of the npm package of the same name is not one of the crate.
    assert_eq!(approvals(&[("fake-tool", true)]).check(key), None);
    assert_eq!(approvals(&[("fake-tool@1.0.0", true)]).check(key), None);
    assert_eq!(approvals(&[("fake-tool", false)]).check(key), Some(false));
    assert_eq!(approvals(&[("fake-tool@1.0.0", false)]).check(key), Some(false));
    assert_eq!(approvals(&[]).check(key), None);
}

#[test]
fn a_crate_tool_is_approved_in_every_version_by_its_crate_name() {
    let policy = |entries: &[(&str, bool)], dangerously_allow_all: bool| {
        let approvals = entries
            .iter()
            .map(|(key, allowed)| ((*key).to_string(), *allowed))
            .collect();
        super::AllowBuildPolicy::from_approvals(&approvals, dangerously_allow_all).unwrap()
    };
    let approvals = |entries: &[(&str, bool)]| policy(entries, false);
    let key = "fake-tool@crate:1.0.0";
    assert_eq!(approvals(&[("crate:fake-tool", true)]).check(key), Some(true));
    assert_eq!(approvals(&[("crate:fake-tool", true)]).check("fake-tool@crate:2.0.0"), Some(true));
    assert_eq!(approvals(&[("crate:other-tool", true)]).check(key), None);
    // The crate name does not approve the npm package of the same name.
    assert_eq!(approvals(&[("crate:fake-tool", true)]).check("fake-tool@1.0.0"), None);
    assert_eq!(approvals(&[("crate:fake-tool", false)]).check(key), Some(false));
    assert_eq!(approvals(&[("crate:fake-tool", false), (key, true)]).check(key), Some(false));
    assert_eq!(
        approvals(&[("crate:fake-tool", true), ("fake-tool", false)]).check(key),
        Some(false),
    );
    assert_eq!(
        approvals(&[("crate:fake-tool", true), ("fake-tool@crate:1.0.0", false)]).check(key),
        Some(false),
    );
    assert_eq!(policy(&[("crate:fake-tool", false)], true).check(key), Some(false));
    assert_eq!(policy(&[("crate:other-tool", false)], true).check(key), Some(true));
}

#[test]
fn a_crate_rule_names_a_crate_alone() {
    for key in ["crate:fake-tool@1.0.0", "crate:", "crate:fake-tool,other-tool"] {
        let approvals = [(key.to_string(), false)].into();
        let error = super::AllowBuildPolicy::from_approvals(&approvals, true).unwrap_err();
        assert!(
            matches!(
                &error,
                pnpm_config::version_policy::VersionPolicyError::InvalidCrateRule { pattern }
                    if pattern == key
            ),
            "{error:?}",
        );
    }
    let approvals = [("crate:fake\u{1b}[2J-tool".to_string(), false)].into();
    let error = super::AllowBuildPolicy::from_approvals(&approvals, false).unwrap_err();
    assert!(
        error.to_string().contains(r#""crate:fake[2J-tool""#),
        "the rule is printed without its control characters: {error}",
    );
}

#[test]
fn deny_capabilities_build_overrides_approvals_and_dangerously_allow_all() {
    let mut config = pnpm_config::Config {
        allow_builds: [("allowed-pkg".to_string(), true)].into(),
        dangerously_allow_all_builds: true,
        ..pnpm_config::Config::default()
    };
    config.deny_capabilities.insert(pnpm_config::PermissionCapability::Build);

    let policy = super::AllowBuildPolicy::from_config(&config).expect("valid policy");
    assert_eq!(policy.check("allowed-pkg@1.0.0"), Some(false));
    assert_eq!(policy.check("other-pkg@1.0.0"), Some(false));
    assert_eq!(policy.check("crate:fake-tool@1.0.0"), Some(false));
}
