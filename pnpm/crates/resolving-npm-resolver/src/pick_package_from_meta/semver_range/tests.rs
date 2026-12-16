use super::{
    MAX_CACHED_RANGE_LEN,
    RangeCache,
    SHARD_CAPACITY,
    SHARD_COUNT,
    cached_range,
    parse_range,
};
use std::{
    sync::Arc,
    thread,
};

const MAX_CACHED_RANGES: usize = SHARD_COUNT * SHARD_CAPACITY;

#[test]
fn cache_hit_and_miss_equivalence_for_valid_invalid_and_oversized_ranges() {
    let cache = RangeCache::new();
    let valid_cases = ["^1.0.0", ">=24 <=27", "*", "~1.2.3", ">=1.0.0 <2.0.0 || ^3.0.0"];
    for range in valid_cases {
        let first = cache.get_or_parse(range).expect("valid range parses on miss");
        let second = cache.get_or_parse(range).expect("valid range parses on hit");
        assert!(Arc::ptr_eq(&first, &second), "cache hit should share Arc for {range}");
        assert!(cache.contains_key(range));
        let uncached = parse_range(range).expect("uncached parse succeeds");
        assert_eq!(first, uncached);
    }

    let invalid_cases = ["invalid", ">>>1.0.0", "1.2.3.4.5"];
    for range in invalid_cases {
        assert_eq!(parse_range(range), None, "expected {range:?} to fail parsing");
        assert_eq!(cache.get_or_parse(range), None);
        assert_eq!(cache.get_or_parse(range), None);
        assert!(cache.contains_key(range), "invalid range should be memoized: {range:?}");
    }

    let oversized_valid = vec!["1.0.0"; 200].join(" || ");
    assert!(oversized_valid.len() > MAX_CACHED_RANGE_LEN);
    assert!(cache.get_or_parse(&oversized_valid).is_some());
    assert!(!cache.contains_key(&oversized_valid), "oversized valid range must bypass cache");

    let oversized_invalid = format!("invalid-{}", "x".repeat(MAX_CACHED_RANGE_LEN));
    assert!(oversized_invalid.len() > MAX_CACHED_RANGE_LEN);
    assert!(cache.get_or_parse(&oversized_invalid).is_none());
    assert!(!cache.contains_key(&oversized_invalid), "oversized invalid range must bypass cache");
}

#[test]
fn strict_capacity_bound_retains_hot_and_recent_entries() {
    let cache = RangeCache::new();
    let hot_ranges = ["^1.0.0", ">=18.0.0 <22.0.0", "~4.17.21", ">=24 <=27"];
    let hot_arcs: Vec<_> = hot_ranges
        .iter()
        .map(|range| cache.get_or_parse(range).expect("hot range parses"))
        .collect();

    let total_cold = 50_000_usize;
    for index in 0..total_cold {
        let cold = format!("^{index}.0.0");
        assert!(cache.get_or_parse(&cold).is_some());
        if index % 500 == 0 {
            for hot in hot_ranges {
                assert!(cache.get_or_parse(hot).is_some());
            }
        }
    }

    let cached_count = cache.len();
    eprintln!("cached_count={cached_count}, max={MAX_CACHED_RANGES}");
    assert!(cached_count <= MAX_CACHED_RANGES);

    for (range, original_arc) in hot_ranges.iter().zip(&hot_arcs) {
        assert!(cache.contains_key(range), "hot range {range} should remain cached");
        let current = cache.get_or_parse(range).expect("hot range still resolves");
        assert!(Arc::ptr_eq(&current, original_arc), "hot range {range} should not be evicted");
    }

    for recent_index in (total_cold - 64)..total_cold {
        let recent = format!("^{recent_index}.0.0");
        assert!(cache.contains_key(&recent), "recent range {recent} should remain cached");
    }

    let evicted_cold = (0..1_000)
        .filter(|index| !cache.contains_key(&format!("^{index}.0.0")))
        .count();
    eprintln!("evicted_cold_from_first_1000={evicted_cold}");
    assert!(evicted_cold > 900, "early cold entries should have been evicted");
}

#[test]
fn eviction_prefers_cold_entries_over_referenced_entries_within_single_shard() {
    let cache = RangeCache::with_shard_capacity(4);
    let keys_in_shard_zero: Vec<String> = (0_usize..)
        .map(|index| format!("^{index}.0.0"))
        .filter(|range| cache.shard_index(range) == 0)
        .take(8)
        .collect();

    let hot_key = &keys_in_shard_zero[0];
    let hot_arc = cache.get_or_parse(hot_key).expect("hot parses");
    for key in &keys_in_shard_zero[1..4] {
        assert!(cache.get_or_parse(key).is_some());
    }
    // Second access sets the Clock reference bit on `hot_key`.
    assert!(Arc::ptr_eq(&cache.get_or_parse(hot_key).expect("hot hit"), &hot_arc));

    for key in &keys_in_shard_zero[4..7] {
        assert!(cache.get_or_parse(key).is_some());
    }

    assert_eq!(cache.len(), 4);
    assert!(cache.contains_key(hot_key), "referenced hot key survives cold churn");
    assert!(Arc::ptr_eq(&cache.get_or_parse(hot_key).expect("hot hit"), &hot_arc));
    for cold_key in &keys_in_shard_zero[1..4] {
        assert!(!cache.contains_key(cold_key), "unreferenced cold key {cold_key} is evicted");
    }
}

#[test]
fn concurrent_lookups_and_churn_stay_bounded_and_consistent() {
    let cache = Arc::new(RangeCache::new());
    let hot_cases: Arc<[_]> = (0..16_usize)
        .map(|index| {
            let range = format!("^{index}.0.0");
            let expected = parse_range(&range);
            (range, expected)
        })
        .collect();
    let handles: Vec<_> = (0..8_usize)
        .map(|worker_id| {
            let cache = Arc::clone(&cache);
            let hot_cases = Arc::clone(&hot_cases);
            thread::spawn(move || {
                for step in 0..3_000_usize {
                    let (hot, expected_hot) = &hot_cases[step % 16];
                    assert_eq!(cache.get_or_parse(hot), *expected_hot);
                    let cold = format!(">={worker_id}.{step}.0 <{worker_id}.{}.0", step + 1);
                    assert_eq!(cache.get_or_parse(&cold), parse_range(&cold));
                    let invalid = format!("invalid-{worker_id}-{step}");
                    assert_eq!(cache.get_or_parse(&invalid), None);
                }
            })
        })
        .collect();

    for handle in handles {
        handle.join().expect("worker thread finishes cleanly");
    }

    let cached_count = cache.len();
    eprintln!("concurrent cached_count={cached_count}, max={MAX_CACHED_RANGES}");
    assert!(cached_count <= MAX_CACHED_RANGES);
}

#[test]
fn global_cached_range_handles_valid_invalid_and_oversized_inputs() {
    let valid_first = cached_range("<=27").expect("<=27 parses");
    let valid_second = cached_range("<=27").expect("<=27 hits cache");
    assert!(Arc::ptr_eq(&valid_first, &valid_second));
    assert!(cached_range("not-a-range").is_none());

    let oversized = vec!["1.0.0"; 200].join(" || ");
    assert!(oversized.len() > MAX_CACHED_RANGE_LEN);
    assert!(cached_range(&oversized).is_some());
    assert!(super::RANGE_CACHE.len() <= MAX_CACHED_RANGES);
}
