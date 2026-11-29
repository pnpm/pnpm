use super::{
    Version,
    is_prerelease,
};
use pretty_assertions::assert_eq;

fn sorted(mut versions: Vec<&str>) -> Vec<&str> {
    versions.sort_by_key(|version| Version::parse(version));
    versions
}

#[test]
fn orders_numbers_by_value() {
    assert_eq!(sorted(vec!["2.36.0", "2.9.2", "2.10.3"]), ["2.9.2", "2.10.3", "2.36.0"]);
}

#[test]
fn orders_a_longer_version_after_its_start() {
    assert_eq!(sorted(vec!["2.33.1+1", "2.33.1", "2.33"]), ["2.33", "2.33.1", "2.33.1+1"]);
}

#[test]
fn orders_letters_before_a_number() {
    assert_eq!(sorted(vec!["1.27.1", "1.27rc3", "1.27rc1"]), ["1.27rc1", "1.27rc3", "1.27.1"]);
}

#[test]
fn orders_patch_levels_that_follow_a_letter() {
    assert_eq!(sorted(vec!["5.3p15", "5.3p9", "5.2p37"]), ["5.2p37", "5.3p9", "5.3p15"]);
}

#[test]
fn ignores_punctuation_and_case() {
    assert_eq!(Version::parse("5.2-p21"), Version::parse("5.2P21"));
}

#[test]
fn orders_a_number_too_long_to_hold_last() {
    assert_eq!(sorted(vec!["99999999999999999999999", "7"]), ["7", "99999999999999999999999"]);
}

#[test]
fn tells_a_prerelease_from_a_release() {
    let prereleases = [
        "2.9pre20220610_45ebaab",
        "3.15.0rc2",
        "3.15.0b4",
        "3.15.0a7",
        "1.27RC1",
        "0-unstable-2026-01-02",
        "1.2.3.dev4",
    ];
    let releases = [
        "2.35.2",
        "2.33.1+1",
        "5.3p15",
        "10.5p1",
        "1.1.1b",
        "8u462-b08",
        "23-ga",
        "2026d",
        "2.44-25",
    ];
    assert_eq!(prereleases.map(is_prerelease), [true; 7]);
    assert_eq!(releases.map(is_prerelease), [false; 9]);
}
