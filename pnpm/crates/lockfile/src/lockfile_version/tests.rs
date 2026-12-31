use super::LockfileVersion;
use pretty_assertions::assert_eq;

#[test]
fn supported_versions_preserve_the_minor() {
    for (input, expected) in [
        ("9.0", LockfileVersion::V9(0)),
        ("9.1", LockfileVersion::V9(1)),
        ("13.0", LockfileVersion::V13(0)),
        ("13.2", LockfileVersion::V13(2)),
    ] {
        let version: LockfileVersion = serde_saphyr::from_str(input).unwrap();
        assert_eq!(version, expected);
        assert_eq!(serde_json::to_value(version).unwrap(), input);
    }
}

#[test]
fn unsupported_majors_report_both_supported_versions() {
    for input in ["6.0", "12.0", "14.0"] {
        let error = serde_saphyr::from_str::<LockfileVersion>(input).unwrap_err();
        let message = error.to_string();
        assert!(message.contains(input), "{message}");
        assert!(message.contains("9.x and 13.x"), "{message}");
    }
}
