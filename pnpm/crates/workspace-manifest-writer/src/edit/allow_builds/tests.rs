use super::allow_build_key_package_name;

#[test]
fn an_escaped_block_key_decodes_but_has_no_text_span() {
    let text = "\"allow\\u0042uilds\":\n  foo: true\n";
    assert_eq!(super::allow_builds_keys_in_text(text), vec!["foo".to_string()]);
    assert!(super::super::scanning::top_level_span(text, "allowBuilds").is_none());
}

#[test]
fn extracts_package_name_across_ascii_scoped_and_utf8_keys() {
    assert_eq!(allow_build_key_package_name("foo"), Some("foo"));
    assert_eq!(allow_build_key_package_name("foo@1.0.0"), Some("foo"));
    assert_eq!(allow_build_key_package_name("@scope/foo@1.0.0"), Some("@scope/foo"));
    assert_eq!(allow_build_key_package_name("ä@1.0.0"), Some("ä"));
    assert_eq!(allow_build_key_package_name("ä@https://example.invalid/a.tgz"), Some("ä"));
    assert_eq!(allow_build_key_package_name("@ä/ü@1.0.0"), Some("@ä/ü"));
    assert_eq!(allow_build_key_package_name("ä@"), None);
    assert_eq!(allow_build_key_package_name("@"), Some("@"));
    assert_eq!(allow_build_key_package_name(""), None);
    assert_eq!(allow_build_key_package_name("crate:cargo-nextest"), Some("crate:cargo-nextest"));
    assert_eq!(allow_build_key_package_name("crate:"), None);
    assert_eq!(allow_build_key_package_name("crate:cargo-nextest@2.0.0"), None);
}
