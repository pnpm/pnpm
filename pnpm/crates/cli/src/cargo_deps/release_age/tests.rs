use super::ReleaseAgePolicy;
use jiff::Timestamp;
use pnpm_cargo_resolver::IndexRelease;
use pnpm_config::Config;
use pnpm_reporter::SilentReporter;

/// A `RecordingReporter` and a `take_warnings` that returns the warning
/// messages it recorded, with state local to the calling test.
macro_rules! recording_reporter {
    () => {
        static WARNINGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

        struct RecordingReporter;
        impl pnpm_reporter::Reporter for RecordingReporter {
            fn emit(event: &pnpm_reporter::LogEvent) {
                if let pnpm_reporter::LogEvent::Global(pnpm_reporter::GlobalLog {
                    level: pnpm_reporter::LogLevel::Warn,
                    message,
                }) = event
                {
                    WARNINGS
                        .lock()
                        .unwrap()
                        .push(message.clone());
                }
            }
        }

        fn take_warnings() -> Vec<String> {
            std::mem::take(&mut *WARNINGS.lock().unwrap())
        }
    };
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

fn picked_version<Reporter: pnpm_reporter::Reporter>(
    policy: &ReleaseAgePolicy,
    releases: Vec<IndexRelease>,
) -> String {
    policy
        .select("demo", releases)
        .unwrap()
        .report::<Reporter>()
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
    recording_reporter!();
    assert_eq!(picked_version::<RecordingReporter>(&policy(|_| {}), releases()), "1.1.0");
    assert_eq!(take_warnings(), Vec::<String>::new());
}

#[test]
fn takes_an_excluded_crate_at_its_newest_release() {
    let policy =
        policy(|config| config.minimum_release_age_exclude = Some(vec!["crate:demo".into()]));
    assert_eq!(picked_version::<SilentReporter>(&policy, releases()), "1.2.0");
}

#[test]
fn takes_an_excluded_version_however_new() {
    let policy =
        policy(|config| config.minimum_release_age_exclude = Some(vec!["crate:demo@1.2.0".into()]));
    assert_eq!(picked_version::<SilentReporter>(&policy, releases()), "1.2.0");
}

#[test]
fn ignores_an_exclusion_of_an_npm_package_of_the_same_name() {
    let policy = policy(|config| {
        config.minimum_release_age_exclude = Some(vec!["demo".into(), "demo@1.2.0".into()]);
    });
    assert_eq!(picked_version::<SilentReporter>(&policy, releases()), "1.1.0");
}

#[test]
fn ignores_npm_name_patterns_that_would_match_a_crate() {
    let policy = policy(|config| {
        config.minimum_release_age_exclude =
            Some(vec!["*".into(), "*demo".into(), "!other".into()]);
    });
    assert_eq!(picked_version::<SilentReporter>(&policy, releases()), "1.1.0");
}

#[test]
fn takes_a_crate_that_a_crate_name_pattern_excludes() {
    let policy =
        policy(|config| config.minimum_release_age_exclude = Some(vec!["crate:de*".into()]));
    assert_eq!(picked_version::<SilentReporter>(&policy, releases()), "1.2.0");
}

#[test]
fn rejects_a_negated_crate_exclusion() {
    for rule in ["crate:!other", "!crate:demo"] {
        let config = Config {
            minimum_release_age: Some(1440),
            minimum_release_age_exclude: Some(vec!["crate:*".into(), rule.into()]),
            ..Config::default()
        };
        let Err(error) = ReleaseAgePolicy::from_config(&config) else {
            panic!("{rule} is an error");
        };
        assert!(error.to_string().contains(rule), "{error}");
    }
}

#[test]
fn falls_back_to_the_oldest_young_release_when_not_strict() {
    let policy = policy(|config| config.minimum_release_age_strict = Some(false));
    let young = vec![
        release("1.2.0", Some("2026-06-09T20:00:00Z")),
        release("1.1.0", Some("2026-06-09T10:00:00Z")),
    ];
    recording_reporter!();
    assert_eq!(picked_version::<RecordingReporter>(&policy, young), "1.1.0");
    let warnings = take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("crate demo"), "{warnings:?}");
    assert!(warnings[0].ends_with("using 1.1.0"), "{warnings:?}");
}

#[test]
fn fails_by_default_when_every_release_is_young() {
    let policy = policy(|_| {});
    let young = vec![release("1.2.0", Some("2026-06-09T20:00:00Z"))];
    let report = policy.select("demo", young).unwrap_err();
    let error = report.to_string();
    assert!(error.contains("crate demo"), "{error}");
    assert!(error.contains("1440 minutes"), "{error}");
    let help = report.help().map(|help| help.to_string());
    assert_eq!(
        help.as_deref(),
        Some("Wait until the release is older, or add crate:demo to minimumReleaseAgeExclude"),
    );
}

#[test]
fn takes_an_undated_release_when_missing_time_is_ignored() {
    let policy = policy(|config| config.minimum_release_age_ignore_missing_time = true);
    recording_reporter!();
    assert_eq!(picked_version::<RecordingReporter>(&policy, vec![release("1.2.0", None)]), "1.2.0");
    let warnings = take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("crate demo 1.2.0"), "{warnings:?}");
}

#[test]
fn fails_on_an_undated_release_when_missing_time_is_not_ignored() {
    let policy = policy(|config| config.minimum_release_age_ignore_missing_time = false);
    let error = policy
        .select("demo", vec![release("1.2.0", None)])
        .unwrap_err()
        .to_string();
    assert!(error.contains("does not record when crate demo 1.2.0 was published"), "{error}");
}

#[test]
fn passes_over_an_undated_release_for_a_mature_one_when_missing_time_is_not_ignored() {
    let policy = policy(|config| config.minimum_release_age_ignore_missing_time = false);
    let releases = vec![release("1.2.0", None), release("1.1.0", Some("2026-06-03T00:00:00Z"))];
    assert_eq!(picked_version::<SilentReporter>(&policy, releases), "1.1.0");
}

#[test]
fn does_not_fall_back_to_an_undated_release_when_missing_time_is_not_ignored() {
    let policy = policy(|config| {
        config.minimum_release_age_ignore_missing_time = false;
        config.minimum_release_age_strict = Some(false);
    });
    let releases = vec![release("1.2.0", Some("2026-06-09T20:00:00Z")), release("1.1.0", None)];
    assert_eq!(picked_version::<SilentReporter>(&policy, releases), "1.2.0");
}

#[test]
fn picks_nothing_from_no_releases() {
    assert!(
        policy(|_| {})
            .select("demo", Vec::new())
            .unwrap()
            .release
            .is_none(),
    );
}

#[test]
fn warns_when_keeping_a_young_release() {
    recording_reporter!();
    policy(|_| {})
        .keep("demo", release("1.2.0", Some("2026-06-09T20:00:00Z")))
        .report::<RecordingReporter>();
    let warnings = take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with("Crate demo 1.2.0 was published less than 1440 minutes ago"),
        "{warnings:?}",
    );
}

#[test]
fn keeps_a_mature_release_without_a_warning() {
    recording_reporter!();
    policy(|_| {})
        .keep("demo", release("1.0.0", Some("2026-05-10T00:00:00Z")))
        .report::<RecordingReporter>();
    assert_eq!(take_warnings(), Vec::<String>::new());
}

#[test]
fn an_age_past_the_earliest_instant_holds_back_every_dated_release() {
    let policy = policy(|config| {
        config.minimum_release_age = Some(u64::MAX);
        config.minimum_release_age_strict = Some(false);
    });
    recording_reporter!();
    assert_eq!(picked_version::<RecordingReporter>(&policy, releases()), "1.0.0");
    assert_eq!(take_warnings().len(), 1);
}
