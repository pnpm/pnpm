mod docs_reference;

use super::{
    DEPRECATED_SETTINGS,
    PNPM_10_BUILD_SETTINGS,
    REMOVED_SETTINGS,
    SETTINGS_OF_OTHER_PNPM_VERSIONS,
    annotate_unknown_setting,
    is_known_setting_key,
};
use pretty_assertions::assert_eq;

/// A deprecated setting is one this pnpm still reads: an unknown key is
/// reported as unrecognized before it can be reported as deprecated.
#[test]
fn every_deprecated_setting_is_a_known_setting() {
    for (key, ..) in DEPRECATED_SETTINGS {
        assert!(is_known_setting_key(key), "{key} is deprecated but not a known setting");
    }
}

#[test]
fn no_removed_setting_is_a_known_setting() {
    for (key, _) in REMOVED_SETTINGS {
        assert!(!is_known_setting_key(key), "{key} is removed but still a known setting");
    }
}

#[test]
fn annotates_a_removed_setting_with_its_replacement() {
    assert_eq!(
        annotate_unknown_setting("registrySupportsTimeField"),
        r#""registrySupportsTimeField" (a pnpm v12 setting, use "supportsTimeField" in "registries")"#,
    );
}

#[test]
fn annotates_a_pnpm_10_build_setting_with_its_replacement() {
    for key in PNPM_10_BUILD_SETTINGS {
        assert!(!is_known_setting_key(key), "{key} is removed but still a known setting");
    }
    assert_eq!(
        annotate_unknown_setting("only-built-dependencies"),
        r#""only-built-dependencies" (a pnpm v10 setting, use "allowBuilds")"#,
    );
}

#[test]
fn recognizes_type_keys_in_both_spellings() {
    assert!(is_known_setting_key("minimumReleaseAge"));
    assert!(is_known_setting_key("minimum-release-age"));
    assert!(is_known_setting_key("nodeLinker"));
}

#[test]
fn recognizes_structured_settings() {
    assert!(is_known_setting_key("packages"));
    assert!(is_known_setting_key("catalogs"));
    assert!(is_known_setting_key("overrides"));
    assert!(is_known_setting_key("autoInstallPeersFromHighestMatch"));
    assert!(is_known_setting_key("externalDependencies"));
    assert!(is_known_setting_key("tasks"));
}

/// `globalShims` has no entry in the mirrored pnpm lists; it must enter
/// through the [`crate::WorkspaceSettings`] field names.
#[test]
fn recognizes_pacquet_only_settings_via_the_struct_fields() {
    assert!(is_known_setting_key("globalShims"));
    assert!(is_known_setting_key("cargo"));
    assert!(is_known_setting_key("tools"));
}

#[test]
fn rejects_typos_and_inventions() {
    assert!(!is_known_setting_key("minimumReleaseAg"));
    assert!(!is_known_setting_key("zzzNotASettingZzz"));
}

#[test]
fn annotates_a_typo_with_the_closest_setting() {
    assert_eq!(
        annotate_unknown_setting("minimumReleaseAg"),
        r#""minimumReleaseAg" (did you mean "minimumReleaseAge"?)"#,
    );
}

#[test]
fn annotates_a_setting_from_another_pnpm_version() {
    assert_eq!(
        annotate_unknown_setting("confirmModulesPurge"),
        r#""confirmModulesPurge" (a pnpm v11 setting)"#,
    );
}

#[test]
fn annotates_a_setting_removed_after_pnpm_v12() {
    assert!(!is_known_setting_key("projectScopedOptionalPeers"));
    assert_eq!(
        annotate_unknown_setting("projectScopedOptionalPeers"),
        r#""projectScopedOptionalPeers" (a pnpm v12 setting)"#,
    );
}

#[test]
fn annotates_an_unmatchable_key_bare() {
    assert_eq!(annotate_unknown_setting("zzzXqjWv"), r#""zzzXqjWv""#);
}

#[test]
fn no_setting_of_other_pnpm_version_is_a_known_setting() {
    for (key, _) in SETTINGS_OF_OTHER_PNPM_VERSIONS {
        assert!(
            !is_known_setting_key(key),
            "{key} is from another pnpm version but still a known setting",
        );
    }
}

#[test]
fn pruned_dead_settings_are_not_known() {
    for key in [
        "global-path",
        "commit-hooks",
        "useStoreServer",
        "useRunningStoreServer",
        "pnpmExecPath",
        "tryLoadDefaultPnpmfile",
        "modulesDirsByProjectName",
        "globalPrefix",
        "ignoreCurrentSpecifiers",
        "autoConfirmAllPrompts",
        "allowNew",
        "executionEnv",
    ] {
        assert!(!is_known_setting_key(key), "{key} is dead and must not be a known setting");
    }
}
