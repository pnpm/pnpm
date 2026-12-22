use super::parse_exact_version;

#[test]
fn accepts_a_strict_version_and_drops_a_leading_v() {
    for (raw, text) in [
        ("1.2.3", "1.2.3"),
        ("v1.2.3", "1.2.3"),
        (" 1.2.3-rc.1 ", "1.2.3-rc.1"),
        ("1.2.3+007", "1.2.3+007"),
    ] {
        assert_eq!(parse_exact_version(raw).map(|(text, _)| text), Some(text), "{raw}");
    }
}

#[test]
fn rejects_a_loose_version() {
    for raw in ["01.2.3", "1.02.3", "1.2.3-01", "1.2.3foo", "1.2", "=1.2.3", "^1.2.3"] {
        assert_eq!(parse_exact_version(raw).map(|(text, _)| text), None, "{raw}");
    }
}
