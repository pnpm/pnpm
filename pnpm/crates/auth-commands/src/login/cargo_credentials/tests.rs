use super::{
    credentials_table,
    is_valid_registry_name,
    record_cargo_login,
    toml_basic_string,
    upsert_credentials_token,
};
use crate::login::Host;

#[test]
fn crates_io_maps_to_the_default_registry_table() {
    assert_eq!(credentials_table("crates-io"), "[registry]");
    assert_eq!(credentials_table("acme"), "[registries.acme]");
}

#[test]
fn registry_names_must_be_bare_toml_keys() {
    assert!(is_valid_registry_name("acme"));
    assert!(is_valid_registry_name("my-registry_2"));
    assert!(!is_valid_registry_name(""));
    assert!(!is_valid_registry_name("acme]"));
    assert!(!is_valid_registry_name("my registry"));
    assert!(!is_valid_registry_name("a.b"));
}

#[test]
fn a_missing_file_gains_the_table_and_token() {
    assert_eq!(
        upsert_credentials_token("", "[registries.acme]", "tok"),
        "[registries.acme]\ntoken = \"tok\"\n",
    );
}

#[test]
fn an_existing_table_gains_a_token_and_keeps_the_rest() {
    let text = "[registry]\ntoken = \"old\"\n\n[registries.other]\ntoken = \"keep\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registries.acme]", "tok"),
        "[registry]\ntoken = \"old\"\n\n[registries.other]\ntoken = \"keep\"\n\n[registries.acme]\ntoken = \"tok\"\n",
    );
}

#[test]
fn an_existing_token_is_replaced_in_place() {
    let text = "# cargo credentials\n[registries.acme]\ntoken = \"old\"\nother = 1\n";
    assert_eq!(
        upsert_credentials_token(text, "[registries.acme]", "new"),
        "# cargo credentials\n[registries.acme]\ntoken = \"new\"\nother = 1\n",
    );
}

#[test]
fn quoted_and_commented_headers_and_keys_match() {
    let text = "[registries.acme] # work\n\"token\" = \"old\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registries.acme]", "new"),
        "[registries.acme] # work\ntoken = \"new\"\n",
    );
    let text = "[\"registries\".\"acme\"]\ntoken = \"old\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registries.acme]", "new"),
        "[\"registries\".\"acme\"]\ntoken = \"new\"\n",
    );
}

#[test]
fn the_default_registry_table_is_updated_without_touching_named_ones() {
    let text = "[registries.acme]\ntoken = \"keep\"\n\n[registry]\ntoken = \"old\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registry]", "new"),
        "[registries.acme]\ntoken = \"keep\"\n\n[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn a_token_key_in_another_table_is_not_replaced() {
    let text = "[registries.acme]\ntoken = \"keep\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registry]", "new"),
        "[registries.acme]\ntoken = \"keep\"\n\n[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn tokens_are_escaped_as_toml_basic_strings() {
    assert_eq!(toml_basic_string(r#"a"b\c"#), r#""a\"b\\c""#);
    assert_eq!(toml_basic_string("a\u{7f}b"), r#""a\u007Fb""#);
    assert_eq!(
        upsert_credentials_token("", "[registry]", r#"a"b"#),
        "[registry]\ntoken = \"a\\\"b\"\n",
    );
}

#[test]
fn a_header_inside_a_multiline_string_is_not_a_table() {
    let text = "description = \"\"\"\n[registry]\nnote\n\"\"\"\n\n[registry]\ntoken = \"old\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registry]", "new"),
        "description = \"\"\"\n[registry]\nnote\n\"\"\"\n\n[registry]\ntoken = \"new\"\n",
    );
    let text = "description = '''\n[registries.acme]\n'''\n";
    assert_eq!(
        upsert_credentials_token(text, "[registries.acme]", "new"),
        "description = '''\n[registries.acme]\n'''\n\n[registries.acme]\ntoken = \"new\"\n",
    );
}

#[test]
fn triple_quotes_in_a_comment_do_not_open_a_string() {
    let text = "# \"\"\"\n[registries.acme]\ntoken = \"old\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registries.acme]", "new"),
        "# \"\"\"\n[registries.acme]\ntoken = \"new\"\n",
    );
}

#[test]
fn an_escaped_quote_does_not_close_a_multiline_basic_string() {
    let text = "description = \"\"\"\nkeep \\\"[registry]\\\" here\n\"\"\"\n\n[registry]\ntoken = \"old\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registry]", "new"),
        "description = \"\"\"\nkeep \\\"[registry]\\\" here\n\"\"\"\n\n[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn a_dotted_key_token_is_updated_in_place_without_a_duplicate_table() {
    let text = "registry.token = \"old\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registry]", "new"),
        "registry = { token = \"new\" }\n",
    );
    let text = "registries.acme.token = \"old\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registries.acme]", "new"),
        "registries = { acme = { token = \"new\" } }\n",
    );
}

#[test]
fn an_inline_table_token_is_updated_in_place_without_a_duplicate_table() {
    let text = "registry = { token = \"old\", other = 1 }\n";
    assert_eq!(
        upsert_credentials_token(text, "[registry]", "new"),
        "registry = { other = 1, token = \"new\" }\n",
    );
}

#[test]
fn an_empty_string_before_a_multiline_string_does_not_swallow_the_delimiter() {
    let text = "description = [\"\", \"\"\"\n[registry]\n\"\"\"]\n\n[registry]\ntoken = \"old\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registry]", "new"),
        "description = [\"\", \"\"\"\n[registry]\n\"\"\"]\n\n[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn a_multiline_token_value_is_replaced_as_a_whole() {
    let text = "[registry]\ntoken = '''\nold\n'''\nother = 1\n";
    assert_eq!(
        upsert_credentials_token(text, "[registry]", "new"),
        "[registry]\ntoken = \"new\"\nother = 1\n",
    );
    let text = "[registry]\ntoken = \"\"\"\nold\n\"\"\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registry]", "new"),
        "[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn a_table_named_like_the_probe_is_not_confused_with_its_parent() {
    let text = "[registries]\ntoken = \"parent\"\n\n[registries.__pnpm_probe__]\ntoken = \"old\"\n";
    assert_eq!(
        upsert_credentials_token(text, "[registries.__pnpm_probe__]", "new"),
        "[registries]\ntoken = \"parent\"\n\n[registries.__pnpm_probe__]\ntoken = \"new\"\n",
    );
}

#[test]
fn a_file_without_a_trailing_newline_still_ends_with_one() {
    assert_eq!(
        upsert_credentials_token("[registry]\ntoken = \"old\"", "[registry]", "new"),
        "[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn record_cargo_login_creates_and_then_replaces_the_token_on_a_real_fs() {
    let dir = tempfile::TempDir::new().unwrap();
    record_cargo_login::<Host>(Some(dir.path()), "acme", "first").unwrap();
    let path = dir.path().join("credentials.toml");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[registries.acme]\ntoken = \"first\"\n");
    record_cargo_login::<Host>(Some(dir.path()), "acme", "second").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[registries.acme]\ntoken = \"second\"\n");
}

#[test]
fn an_unreadable_legacy_credentials_file_is_an_error_not_a_fallback() {
    let dir = tempfile::TempDir::new().unwrap();
    // A directory cannot be read as a file, and is not NotFound.
    std::fs::create_dir(dir.path().join("credentials")).unwrap();
    let error = record_cargo_login::<Host>(Some(dir.path()), "crates-io", "new").unwrap_err();
    assert!(matches!(error, crate::login::LoginError::ReadCargoCredentials { .. }));
    assert!(
        !dir.path()
            .join("credentials.toml")
            .exists(),
    );
}

#[test]
fn a_legacy_credentials_file_wins_over_credentials_toml() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("credentials"), "[registry]\ntoken = \"legacy\"\n").unwrap();
    record_cargo_login::<Host>(Some(dir.path()), "crates-io", "new").unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("credentials")).unwrap(),
        "[registry]\ntoken = \"new\"\n",
    );
    assert!(
        !dir.path()
            .join("credentials.toml")
            .exists(),
    );
}
