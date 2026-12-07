use super::ParsedVersion;
use node_semver::{
    MAX_SAFE_INTEGER,
    Version,
};

fn parsed(text: &str) -> ParsedVersion {
    ParsedVersion::parse(text).expect("a valid version")
}

#[test]
fn increments_drop_the_prerelease_and_build_metadata() {
    let version = parsed("1.2.3-beta.1+build.5");
    assert_eq!(version.next_major().to_string(), "2.0.0");
    assert_eq!(version.next_minor().to_string(), "1.3.0");
    assert_eq!(version.next_patch().to_string(), "1.2.4");
}

#[test]
fn increments_follow_the_version() {
    for text in ["0.0.0", "0.0.1-0", "1.2.3", "1.2.3-rc.1", "4.0.0+build"] {
        let version = parsed(text);
        let next_patch = version.next_patch();
        let next_minor = version.next_minor();
        let next_major = version.next_major();
        assert!(*version.version() < next_patch, "{text}");
        assert!(next_patch < next_minor, "{text}");
        assert!(next_minor < next_major, "{text}");
    }
}

#[test]
fn increments_of_the_largest_parsed_numbers_do_not_overflow() {
    let largest = format!("{MAX_SAFE_INTEGER}.{MAX_SAFE_INTEGER}.{MAX_SAFE_INTEGER}");
    let version = parsed(&largest);
    assert_eq!(version.next_major().major, MAX_SAFE_INTEGER + 1);
    assert_eq!(version.next_minor().minor, MAX_SAFE_INTEGER + 1);
    assert_eq!(version.next_patch().patch, MAX_SAFE_INTEGER + 1);
}

#[test]
fn parsing_rejects_what_the_parser_rejects() {
    let too_large = format!("{}.0.0", MAX_SAFE_INTEGER + 1);
    assert!(ParsedVersion::parse(&too_large).is_err());
    assert!(ParsedVersion::parse("1.2").is_err());
    assert!("1.2.3".parse::<ParsedVersion>().is_ok());
}

#[test]
fn into_version_returns_the_parsed_version() {
    let expected = Version::parse("1.2.3-alpha+build").unwrap();
    assert_eq!(parsed("1.2.3-alpha+build").into_version(), expected);
}
