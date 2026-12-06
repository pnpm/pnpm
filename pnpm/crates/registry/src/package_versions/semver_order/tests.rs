use pipe_trait::Pipe;
use pretty_assertions::assert_eq;

use crate::PackageVersions;

/// `PackageVersions` built from bare version strings, each with an empty
/// manifest fragment, so a version that does not parse can be listed.
fn versions_listing(versions: &[&str]) -> PackageVersions {
    versions
        .iter()
        .map(|version| (version.to_string(), serde_json::json!({})))
        .collect::<serde_json::Map<_, _>>()
        .pipe(serde_json::Value::Object)
        .pipe(serde_json::from_value)
        .expect("fragments deserialize")
}

fn descending_keys(versions: &PackageVersions) -> Vec<&str> {
    versions
        .semver_order()
        .descending()
        .map(|(index, _)| versions.key(index))
        .collect()
}

#[test]
fn ranks_parsed_versions_from_highest_to_lowest_and_leaves_out_the_rest() {
    let versions = versions_listing(&["1.0.0", "10.0.0", "2.0.0-beta.1", "2.0.0", "not-a-version"]);
    assert_eq!(descending_keys(&versions), ["10.0.0", "2.0.0", "2.0.0-beta.1", "1.0.0"]);
    assert_eq!(versions.semver_order().len(), 4);
}

#[test]
fn equal_versions_keep_the_lexical_order_of_their_strings() {
    let versions = versions_listing(&["v1.2.3", "1.2.3+b", "1.2.3", "1.2.3+a"]);
    assert_eq!(descending_keys(&versions), ["1.2.3", "1.2.3+a", "1.2.3+b", "v1.2.3"]);
}

#[test]
fn highest_and_lowest_take_the_lexically_first_admitted_tie() {
    let versions = versions_listing(&["0.9.0", "v1.0.0", "1.0.0", "1.0.0+build", "2.0.0"]);
    let order = versions.semver_order();
    let key = |index: Option<_>| index.map(|index| versions.key(index));
    let not_plain = |index| versions.key(index) != "1.0.0";
    let below_two = |_, version: &node_semver::Version| version.major < 2;
    let one_dot = |_, version: &node_semver::Version| version.major == 1;

    assert_eq!(key(order.highest(below_two)), Some("1.0.0"));
    assert_eq!(
        key(order.highest(|index, version| one_dot(index, version) && not_plain(index))),
        Some("1.0.0+build"),
    );
    assert_eq!(key(order.lowest(one_dot)), Some("1.0.0"));
    assert_eq!(
        key(order.lowest(|index, version| one_dot(index, version) && not_plain(index))),
        Some("1.0.0+build"),
    );
    assert_eq!(key(order.lowest(|_, _| true)), Some("0.9.0"));
    assert_eq!(key(order.highest(|_, version| version.major > 2)), None);
    assert_eq!(key(order.lowest(|_, version| version.major > 2)), None);
}

/// `highest` and `lowest` checked against a scan of every listed version,
/// on random listings dense with versions of equal precedence and with a
/// random `accept`, so the walk and its tie rule are exercised beyond the
/// hand-picked cases.
#[test]
fn highest_and_lowest_agree_with_a_scan_of_every_version() {
    const SPELLINGS: [&str; 10] = [
        "0.9.0",
        "1.0.0",
        "1.0.0+a",
        "1.0.0+b",
        "v1.0.0",
        "1.0.1",
        "2.0.0-rc.1",
        "2.0.0",
        "2.0.0+z",
        "not-a-version",
    ];
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..5_000 {
        let spelling_mask = (1 << SPELLINGS.len()) - 1;
        let listed_mask = next() & spelling_mask;
        let rejected_mask = next() & spelling_mask;
        let listed = SPELLINGS
            .iter()
            .enumerate()
            .filter(|(bit, _)| listed_mask & (1 << bit) != 0)
            .map(|(_, spelling)| *spelling)
            .collect::<Vec<_>>();
        let versions = versions_listing(&listed);
        let is_accepted = |key: &str| {
            let bit = SPELLINGS
                .iter()
                .position(|spelling| *spelling == key)
                .expect("every key is one of the spellings");
            rejected_mask & (1 << bit) == 0
        };
        let accepted = listed
            .iter()
            .filter(|key| is_accepted(key))
            .filter_map(|key| {
                key.pipe(node_semver::Version::parse)
                    .ok()
                    .map(|version| (version, *key))
            })
            .collect::<Vec<_>>();
        let expected_highest = accepted
            .iter()
            .max_by(|(left, left_key), (right, right_key)| {
                left.cmp(right)
                    .then_with(|| right_key.cmp(left_key))
            })
            .map(|(_, key)| *key);
        let expected_lowest = accepted
            .iter()
            .min_by(|(left, left_key), (right, right_key)| {
                left.cmp(right)
                    .then_with(|| left_key.cmp(right_key))
            })
            .map(|(_, key)| *key);
        let order = versions.semver_order();
        let accept = |index, _: &node_semver::Version| is_accepted(versions.key(index));
        let context = format!("{listed:?} rejecting {rejected_mask:#012b}");
        assert_eq!(
            order
                .highest(accept)
                .map(|index| versions.key(index)),
            expected_highest,
            "{context}",
        );
        assert_eq!(
            order
                .lowest(accept)
                .map(|index| versions.key(index)),
            expected_lowest,
            "{context}",
        );
    }
}

#[test]
fn a_filtered_view_ranks_only_its_own_versions() {
    let versions = versions_listing(&["1.0.0", "2.0.0", "3.0.0"]);
    assert_eq!(descending_keys(&versions), ["3.0.0", "2.0.0", "1.0.0"]);
    let filtered = versions.filtered(|version| version != "3.0.0");
    assert_eq!(descending_keys(&filtered), ["2.0.0", "1.0.0"]);
}

#[test]
fn index_of_finds_listed_versions_only() {
    let versions = versions_listing(&["1.0.0", "2.0.0"]);
    let index = versions.index_of("2.0.0").expect("2.0.0 is listed");
    assert_eq!(versions.key(index), "2.0.0");
    assert_eq!(versions.index_of("3.0.0"), None);
}

/// The canonical spellings must parse to what `Version::parse` produces,
/// build metadata included, and every other spelling must reach it.
#[test]
fn parse_version_agrees_with_the_general_parser() {
    let canonical = [
        "0.0.0",
        "1.2.3",
        "01.002.0003",
        "900719925474099.0.0",
        "0.0.900719925474099",
        "1.2.3-beta",
        "1.2.3-beta.1",
        "1.2.3--beta",
        "1.2.3-beta-1.007",
        "1.2.3-18446744073709551616",
        "1.2.3+build",
        "1.2.3+build.5",
        "1.2.3-0+build.5-x",
        "1.2.3-rc.1+exp.sha.5114f85",
    ];
    let other = [
        "",
        "1",
        "1.2",
        "1.2.3.4",
        "1..3",
        ".1.2",
        "1.2.",
        "v1.2.3",
        "V1.2.3",
        "=1.2.3",
        " 1.2.3",
        "1.2.3 ",
        "+1.2.3",
        "1.+2.3",
        "1.2.3beta",
        "1.2.3-",
        "1.2.3+",
        "1.2.3-beta.",
        "1.2.3-.beta",
        "1.2.3-beta..1",
        "1.2.3+build+again",
        "1.2.3-be_ta",
        "1.2.3-ı",
        "900719925474100.0.0",
        "0.0.900719925474100",
        "18446744073709551616.0.0",
        "1.2.x",
        "١.2.3",
    ];
    let over_long = format!("1.2.3-{}", "a".repeat(node_semver::MAX_LENGTH));
    for key in canonical
        .iter()
        .chain(&other)
        .copied()
        .chain([over_long.as_str()])
    {
        assert_parses_like_the_general_parser(key);
    }
    for key in canonical {
        assert!(super::canonical_version(key).is_some(), "{key:?} skips the general parser");
    }
    for key in other
        .iter()
        .copied()
        .chain([over_long.as_str()])
    {
        assert_eq!(super::canonical_version(key), None, "{key:?} goes to the general parser");
    }
}

/// Random strings over the characters a version is spelled with, so that
/// the boundaries between the canonical spellings and the rest are
/// exercised beyond the hand-picked cases.
#[test]
fn parse_version_agrees_with_the_general_parser_on_random_spellings() {
    const ALPHABET: &[char] = &['0', '1', '9', '.', '.', '-', '+', 'a', 'Z', 'v', ' ', '_', 'ı'];
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..50_000 {
        let length = next() % 16;
        let key: String = (0..length)
            .map(|_| ALPHABET[(next() % ALPHABET.len() as u64) as usize])
            .collect();
        assert_parses_like_the_general_parser(&key);
    }
}

fn assert_parses_like_the_general_parser(key: &str) {
    let expected = key
        .pipe(node_semver::Version::parse)
        .ok()
        .map(|version| format!("{version:?}"));
    let actual = key
        .pipe(super::parse_version)
        .map(|version| format!("{version:?}"));
    assert_eq!(actual, expected, "{key:?}");
}
