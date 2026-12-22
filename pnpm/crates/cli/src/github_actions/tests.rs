use super::{
    action_matcher,
    opted_in,
    release_age,
    selects_actions_only,
    without_action_selectors,
};
use pnpm_config::Config;

fn strings(items: &[&str]) -> Vec<String> {
    items
        .iter()
        .map(|item| (*item).to_string())
        .collect()
}

#[test]
fn workflow_files_are_read_only_when_opted_in() {
    let mut config = Config::new();
    assert!(!opted_in(false, &config));
    assert!(opted_in(true, &config));

    config.update_config.github_actions = Some(false);
    assert!(!opted_in(false, &config));
    assert!(opted_in(true, &config));

    config.update_config.github_actions = Some(true);
    assert!(opted_in(false, &config));
}

#[test]
fn keeps_purl_selectors_as_package_selectors_when_github_actions_are_enabled() {
    let selectors = strings(&[
        "pkg:npm/pkg-a",
        "!pkg:npm/pkg-b",
        "pkg:cargo/serde",
        "pkg:pypi/requests",
        "actions/checkout",
        "!actions/cache/save",
    ]);
    assert_eq!(
        without_action_selectors(&selectors),
        strings(&["pkg:npm/pkg-a", "!pkg:npm/pkg-b", "pkg:cargo/serde", "pkg:pypi/requests"]),
    );
}

#[test]
fn negated_action_selectors_do_not_skip_package_updates() {
    for (raw, actions_only) in [
        (&[][..], false),
        (&["actions/checkout"][..], true),
        (&["actions/checkout", "!lodash"][..], true),
        (&["actions/cache", "!actions/cache/save"][..], true),
        (&["!actions/checkout"][..], false),
        (&["!actions/cache/save"][..], false),
        (&["!lodash"][..], false),
        (&["!actions/checkout", "!lodash"][..], false),
        (&["pkg:npm/pkg-a"][..], false),
        (&["actions/checkout", "lodash"][..], false),
        (&["react", "actions/checkout", "!lodash"][..], false),
    ] {
        let raw = strings(raw);
        let packages = without_action_selectors(&raw);
        assert_eq!(selects_actions_only(&raw, &packages), actions_only, "raw: {raw:?}");
    }
}

#[test]
fn drops_orphan_negated_package_selectors_when_only_actions_are_positively_selected() {
    assert_eq!(without_action_selectors(&strings(&["actions/checkout", "!lodash"])), strings(&[]));
    assert_eq!(without_action_selectors(&strings(&["!lodash"])), strings(&["!lodash"]));
    assert_eq!(
        without_action_selectors(&strings(&["!actions/checkout", "!lodash"])),
        strings(&["!lodash"]),
    );
    assert_eq!(
        without_action_selectors(&strings(&["react", "actions/checkout", "!lodash"])),
        strings(&["react", "!lodash"]),
    );
}

/// An age whose cutoff precedes the earliest timestamp holds back every
/// tagged version, as a lesser age that rejects every version does.
#[test]
fn an_age_past_the_earliest_timestamp_holds_back_every_version() {
    let config = Config { minimum_release_age: Some(u64::MAX), ..Config::new() };
    let policy = release_age(&config).expect("derive the policy").expect("minimumReleaseAge is on");
    assert_eq!(policy.published_by, jiff::Timestamp::MIN);
}

#[test]
fn update_ignore_deps_hold_back_matching_actions() {
    let mut config = Config::new();
    config.update_config.ignore_dependencies =
        Some(strings(&["actions/checkout", "actions/cache", "owner/*", "react*", "*"]));

    let every_action = action_matcher(&[], &config).expect("an ignore list builds a matcher");
    for ignored in ["actions/checkout", "actions/cache", "actions/cache/save", "owner/repo"] {
        assert!(!every_action.matches(ignored), "{ignored} should be ignored");
    }
    assert!(every_action.matches("actions/setup-node"));
    assert!(every_action.matches("reactivecircus/android-emulator-runner"));

    let selected =
        action_matcher(&strings(&["actions/*"]), &config).expect("selectors build a matcher");
    assert!(!selected.matches("actions/checkout"));
    assert!(selected.matches("actions/setup-node"));
}

#[test]
fn update_ignore_deps_exceptions_keep_their_actions() {
    let mut config = Config::new();
    config.update_config.ignore_dependencies = Some(strings(&["actions/*", "!actions/checkout"]));

    let every_action = action_matcher(&[], &config).expect("an ignore list builds a matcher");
    assert!(every_action.matches("actions/checkout"));
    assert!(!every_action.matches("actions/cache"));
    assert!(every_action.matches("owner/repo"));

    let named = action_matcher(&strings(&["actions/checkout"]), &config)
        .expect("selectors build a matcher");
    assert!(named.matches("actions/checkout"));
}

#[test]
fn package_only_ignore_deps_leave_actions_alone() {
    let mut config = Config::new();
    config.update_config.ignore_dependencies = Some(strings(&["*", "!actions/checkout"]));
    assert!(action_matcher(&[], &config).is_none());
}

#[test]
fn no_selectors_and_no_ignore_deps_match_every_action() {
    assert!(action_matcher(&[], &Config::new()).is_none());
}
