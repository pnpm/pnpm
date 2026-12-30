use super::equivalence::reference_time_moved_back;

#[test]
fn reference_time_drifts_only_when_it_moves_back() {
    let at = |value: &str| pnpm_time::parse_rfc3339(value).expect("valid");
    let now = at("2026-03-01T00:00:00Z");
    let early = Some("2026-01-01T00:00:00Z");
    let late = Some("2026-02-01T00:00:00Z");
    let ahead = Some("2026-03-01T00:05:00Z");
    assert!(!reference_time_moved_back(early, late, now), "moved forward");
    assert!(!reference_time_moved_back(early, early, now), "unchanged");
    assert!(!reference_time_moved_back(early, None, now), "removed while in the past");
    assert!(!reference_time_moved_back(None, None, now), "never set");
    assert!(reference_time_moved_back(late, early, now), "moved back");
    assert!(reference_time_moved_back(None, early, now), "set where the record used its own clock");
    assert!(reference_time_moved_back(ahead, None, now), "removed while ahead of the clock");
}

#[test]
fn settings_digest_is_stable_across_key_order_but_tracks_changes() {
    let mut config = pnpm_config::Config::new();
    let mut overrides = indexmap::IndexMap::from([
        ("alpha".to_string(), "1".to_string()),
        ("beta".to_string(), "2".to_string()),
    ]);
    config.overrides = Some(overrides.clone());
    let digest = super::settings_digest(&config).unwrap();
    overrides.reverse();
    config.overrides = Some(overrides.clone());
    assert_eq!(super::settings_digest(&config).as_ref(), Some(&digest));
    overrides["alpha"] = "3".to_string();
    config.overrides = Some(overrides);
    assert_ne!(super::settings_digest(&config).as_ref(), Some(&digest));
}
