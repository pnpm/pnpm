use super::ReleaseAgePolicy;
use jiff::Timestamp;
use pnpm_cargo_resolver::IndexRelease;
use pnpm_config::Config;
use pnpm_reporter::{
    GlobalLog,
    LogEvent,
    LogLevel,
    Reporter,
};
use std::cell::RefCell;

thread_local! {
    static WARNINGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct RecordingReporter;

impl Reporter for RecordingReporter {
    fn emit(event: &LogEvent) {
        if let LogEvent::Global(GlobalLog { level: LogLevel::Warn, message }) = event {
            WARNINGS.with_borrow_mut(|warnings| warnings.push(message.clone()));
        }
    }
}

/// The warnings emitted on this thread since the last call.
fn take_warnings() -> Vec<String> {
    WARNINGS.with_borrow_mut(std::mem::take)
}

const NOW: &str = "2026-06-10T00:00:00Z";

fn policy(adjust: impl FnOnce(&mut Config)) -> ReleaseAgePolicy {
    let mut config = Config {
        minimum_release_age: Some(1440),
        reference_time: Some(NOW.parse().unwrap()),
        ..Config::default()
    };
    adjust(&mut config);
    ReleaseAgePolicy::from_config(&config).unwrap().expect("minimumReleaseAge is on")
}

fn release(version: &str, pubtime: Option<&str>) -> IndexRelease {
    IndexRelease {
        version: version.parse().unwrap(),
        checksum: format!("checksum-{version}"),
        pubtime: pubtime.map(str::parse::<Timestamp>).map(Result::unwrap),
    }
}

/// `1.2.0` a few hours old, `1.1.0` a week old, `1.0.0` a month old.
fn releases() -> Vec<IndexRelease> {
    vec![
        release("1.2.0", Some("2026-06-09T20:00:00Z")),
        release("1.1.0", Some("2026-06-03T00:00:00Z")),
        release("1.0.0", Some("2026-05-10T00:00:00Z")),
    ]
}

fn picked_version(policy: &ReleaseAgePolicy, releases: Vec<IndexRelease>) -> String {
    policy
        .pick::<RecordingReporter>("demo", releases)
        .unwrap()
        .expect("a release is picked")
        .version
        .to_string()
}

#[test]
fn is_off_when_minimum_release_age_is_zero() {
    let config = Config { minimum_release_age: Some(0), ..Config::default() };
    assert!(ReleaseAgePolicy::from_config(&config).unwrap().is_none());
}

#[test]
fn skips_releases_younger_than_minimum_release_age() {
    take_warnings();
    assert_eq!(picked_version(&policy(|_| {}), releases()), "1.1.0");
    assert_eq!(take_warnings(), Vec::<String>::new());
}

#[test]
fn takes_an_excluded_crate_at_its_newest_release() {
    let policy = policy(|config| config.minimum_release_age_exclude = Some(vec!["demo".into()]));
    assert_eq!(picked_version(&policy, releases()), "1.2.0");
}

#[test]
fn takes_an_excluded_version_however_new() {
    let policy =
        policy(|config| config.minimum_release_age_exclude = Some(vec!["demo@1.2.0".into()]));
    assert_eq!(picked_version(&policy, releases()), "1.2.0");
}

#[test]
fn falls_back_to_the_oldest_young_release_when_not_strict() {
    let policy = policy(|config| config.minimum_release_age_strict = Some(false));
    let young = vec![
        release("1.2.0", Some("2026-06-09T20:00:00Z")),
        release("1.1.0", Some("2026-06-09T10:00:00Z")),
    ];
    take_warnings();
    assert_eq!(picked_version(&policy, young), "1.1.0");
    let warnings = take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("crate demo"), "{warnings:?}");
    assert!(warnings[0].ends_with("using 1.1.0"), "{warnings:?}");
}

#[test]
fn fails_when_strict_and_every_release_is_young() {
    let policy = policy(|config| config.minimum_release_age_strict = Some(true));
    let young = vec![release("1.2.0", Some("2026-06-09T20:00:00Z"))];
    let error = policy
        .pick::<RecordingReporter>("demo", young)
        .unwrap_err()
        .to_string();
    assert!(error.contains("crate demo"), "{error}");
    assert!(error.contains("1440 minutes"), "{error}");
}

#[test]
fn takes_an_undated_release_when_missing_time_is_ignored() {
    let policy = policy(|config| config.minimum_release_age_ignore_missing_time = true);
    take_warnings();
    assert_eq!(picked_version(&policy, vec![release("1.2.0", None)]), "1.2.0");
    let warnings = take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("crate demo 1.2.0"), "{warnings:?}");
}

#[test]
fn fails_on_an_undated_release_when_missing_time_is_not_ignored() {
    let policy = policy(|config| config.minimum_release_age_ignore_missing_time = false);
    let error = policy
        .pick::<RecordingReporter>("demo", vec![release("1.2.0", None)])
        .unwrap_err()
        .to_string();
    assert!(error.contains("does not record when crate demo 1.2.0 was published"), "{error}");
}

#[test]
fn picks_nothing_from_no_releases() {
    assert!(
        policy(|_| {})
            .pick::<RecordingReporter>("demo", Vec::new())
            .unwrap()
            .is_none(),
    );
}
