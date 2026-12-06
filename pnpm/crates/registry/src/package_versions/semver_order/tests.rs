use pretty_assertions::assert_eq;

use crate::PackageVersions;

/// `PackageVersions` built from bare version strings, each with an empty
/// manifest fragment, so a version that does not parse can be listed.
fn versions_listing(versions: &[&str]) -> PackageVersions {
    let fragments = versions
        .iter()
        .map(|version| (version.to_string(), serde_json::json!({})))
        .collect::<serde_json::Map<_, _>>();
    serde_json::from_value(serde_json::Value::Object(fragments)).expect("fragments deserialize")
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
