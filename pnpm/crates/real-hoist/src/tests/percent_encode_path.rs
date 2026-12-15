use super::percent_encode_path;
use pretty_assertions::assert_eq;

#[test]
fn keeps_encode_uri_component_unreserved_characters() {
    assert_eq!(percent_encode_path("Az09-_.!~*'()"), "Az09-_.!~*'()");
}

#[test]
fn encodes_reserved_ascii() {
    assert_eq!(percent_encode_path("packages/a b@c#d"), "packages%2Fa%20b%40c%23d");
}

#[test]
fn encodes_non_ascii_as_utf8_bytes() {
    assert_eq!(percent_encode_path("feat/über"), "feat%2F%C3%BCber");
    assert_eq!(percent_encode_path("pkgs/日本"), "pkgs%2F%E6%97%A5%E6%9C%AC");
}
