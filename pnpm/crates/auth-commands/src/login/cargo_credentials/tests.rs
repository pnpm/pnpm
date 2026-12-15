use super::{
    credentials_table,
    is_valid_registry_name,
    record_cargo_login,
    upsert_credentials_token,
};
use crate::login::Host;

/// Compare two rendered TOML documents, printing both sides unescaped on
/// failure: `assert_eq!` Debug-escapes multiline strings, which hides the
/// diff.
fn assert_toml_eq(actual: &str, expected: &str) {
    assert_eq!(actual, expected, "\n--- actual ---\n{actual}\n--- expected ---\n{expected}");
}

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
    assert_toml_eq(
        &upsert_credentials_token("", "[registries.acme]", "tok").unwrap(),
        "[registries.acme]\ntoken = \"tok\"\n",
    );
}

#[test]
fn an_existing_table_gains_a_token_and_keeps_the_rest() {
    let text = "[registry]\ntoken = \"old\"\n\n[registries.other]\ntoken = \"keep\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registries.acme]", "tok").unwrap(),
        "[registry]\ntoken = \"old\"\n\n[registries.other]\ntoken = \"keep\"\n\n[registries.acme]\ntoken = \"tok\"\n",
    );
}

#[test]
fn an_existing_token_is_replaced_in_place() {
    let text = "# cargo credentials\n[registries.acme]\ntoken = \"old\"\nother = 1\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registries.acme]", "new").unwrap(),
        "# cargo credentials\n[registries.acme]\ntoken = \"new\"\nother = 1\n",
    );
}

#[test]
fn quoted_and_commented_headers_and_keys_match() {
    // A quoted key is the same key, and the in-place replacement keeps its
    // spelling instead of reformatting it.
    let text = "[registries.acme] # work\n\"token\" = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registries.acme]", "new").unwrap(),
        "[registries.acme] # work\n\"token\" = \"new\"\n",
    );
    let text = "[\"registries\".\"acme\"]\ntoken = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registries.acme]", "new").unwrap(),
        "[\"registries\".\"acme\"]\ntoken = \"new\"\n",
    );
}

#[test]
fn the_default_registry_table_is_updated_without_touching_named_ones() {
    let text = "[registries.acme]\ntoken = \"keep\"\n\n[registry]\ntoken = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "[registries.acme]\ntoken = \"keep\"\n\n[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn a_token_key_in_another_table_is_not_replaced() {
    let text = "[registries.acme]\ntoken = \"keep\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "[registries.acme]\ntoken = \"keep\"\n\n[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn tokens_round_trip_through_the_written_toml() {
    for token in ["plain", r#"a"b\c"#, "a\u{7f}b", "new\nline"] {
        let out = upsert_credentials_token("", "[registry]", token).unwrap();
        let parsed: toml::Table = toml::from_str(&out).unwrap();
        assert_eq!(parsed["registry"]["token"].as_str().unwrap(), token);
    }
}

#[test]
fn a_header_inside_a_multiline_string_is_not_a_table() {
    let text = "description = \"\"\"\n[registry]\nnote\n\"\"\"\n\n[registry]\ntoken = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "description = \"\"\"\n[registry]\nnote\n\"\"\"\n\n[registry]\ntoken = \"new\"\n",
    );
    let text = "description = '''\n[registries.acme]\n'''\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registries.acme]", "new").unwrap(),
        "description = '''\n[registries.acme]\n'''\n\n[registries.acme]\ntoken = \"new\"\n",
    );
}

#[test]
fn triple_quotes_in_a_comment_do_not_open_a_string() {
    let text = "# \"\"\"\n[registries.acme]\ntoken = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registries.acme]", "new").unwrap(),
        "# \"\"\"\n[registries.acme]\ntoken = \"new\"\n",
    );
}

#[test]
fn an_escaped_quote_does_not_close_a_multiline_basic_string() {
    let text = "description = \"\"\"\nkeep \\\"[registry]\\\" here\n\"\"\"\n\n[registry]\ntoken = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "description = \"\"\"\nkeep \\\"[registry]\\\" here\n\"\"\"\n\n[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn escaped_triple_quotes_do_not_close_a_multiline_basic_string() {
    let text = "description = \"\"\"\n[registry] inside \\\"\\\"\\\" not a close\n\"\"\"\n\n[registry]\ntoken = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "description = \"\"\"\n[registry] inside \\\"\\\"\\\" not a close\n\"\"\"\n\n[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn an_array_table_header_ends_the_section_so_nested_tokens_are_preserved() {
    let text = "[registry]\n[[registry.extra]]\ntoken = \"nested\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "[registry]\ntoken = \"new\"\n[[registry.extra]]\ntoken = \"nested\"\n",
    );
    let text = "[registries.acme]\ntoken = \"old\"\n\n[registries]\n[[registries.other]]\ntoken = \"nested\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registries.acme]", "new").unwrap(),
        "[registries.acme]\ntoken = \"new\"\n\n[registries]\n[[registries.other]]\ntoken = \"nested\"\n",
    );
}

#[test]
fn a_dotted_key_token_is_updated_in_place_without_a_duplicate_table() {
    let text = "registry.token = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "registry.token = \"new\"\n",
    );
    let text = "registries.acme.token = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registries.acme]", "new").unwrap(),
        "registries.acme.token = \"new\"\n",
    );
}

#[test]
fn an_inline_table_token_is_updated_in_place_without_a_duplicate_table() {
    let text = "registry = { token = \"old\", other = 1 }\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "registry = { token = \"new\", other = 1 }\n",
    );
}

#[test]
fn an_empty_string_before_a_multiline_string_does_not_swallow_the_delimiter() {
    let text = "description = [\"\", \"\"\"\n[registry]\n\"\"\"]\n\n[registry]\ntoken = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "description = [\"\", \"\"\"\n[registry]\n\"\"\"]\n\n[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn a_multiline_token_value_is_replaced_as_a_whole() {
    let text = "[registry]\ntoken = '''\nold\n'''\nother = 1\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "[registry]\ntoken = \"new\"\nother = 1\n",
    );
    let text = "[registry]\ntoken = \"\"\"\nold\n\"\"\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn a_table_named_like_the_probe_is_not_confused_with_its_parent() {
    let text = "[registries]\ntoken = \"parent\"\n\n[registries.__pnpm_probe__]\ntoken = \"old\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registries.__pnpm_probe__]", "new").unwrap(),
        "[registries]\ntoken = \"parent\"\n\n[registries.__pnpm_probe__]\ntoken = \"new\"\n",
    );
}

#[test]
fn an_invalid_document_is_an_error_not_a_broken_write() {
    let text = "[registries.acme]\ntoken = \"old\"\n[registries.acme]\n";
    let result = upsert_credentials_token(text, "[registries.acme]", "new");
    assert!(result.is_err(), "expected a parse error, got {result:?}");
}

#[test]
fn a_file_without_a_trailing_newline_still_ends_with_one() {
    assert_toml_eq(
        &upsert_credentials_token("[registry]\ntoken = \"old\"", "[registry]", "new").unwrap(),
        "[registry]\ntoken = \"new\"\n",
    );
}

#[test]
fn record_cargo_login_creates_and_then_replaces_the_token_on_a_real_fs() {
    let dir = tempfile::TempDir::new().unwrap();
    record_cargo_login::<Host>(Some(dir.path()), "acme", "first").unwrap();
    let path = dir.path().join("credentials.toml");
    assert_toml_eq(
        &std::fs::read_to_string(&path).unwrap(),
        "[registries.acme]\ntoken = \"first\"\n",
    );
    record_cargo_login::<Host>(Some(dir.path()), "acme", "second").unwrap();
    assert_toml_eq(
        &std::fs::read_to_string(&path).unwrap(),
        "[registries.acme]\ntoken = \"second\"\n",
    );
}

#[test]
fn an_unreadable_legacy_credentials_file_is_an_error_not_a_fallback() {
    let dir = tempfile::TempDir::new().unwrap();
    // A directory cannot be read as a file, and is not NotFound.
    std::fs::create_dir(dir.path().join("credentials")).unwrap();
    let error = record_cargo_login::<Host>(Some(dir.path()), "crates-io", "new").unwrap_err();
    assert!(
        matches!(error, crate::login::LoginError::ReadCargoCredentials { .. }),
        "unexpected error: {error:?}",
    );
    assert!(
        !dir.path()
            .join("credentials.toml")
            .exists(),
    );
}

#[test]
fn an_unparsable_credentials_file_is_an_error_not_a_broken_write() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("credentials.toml");
    std::fs::write(&path, "[registry]\ntoken = \"old\"\n[registry]\n").unwrap();
    let error = record_cargo_login::<Host>(Some(dir.path()), "crates-io", "new").unwrap_err();
    assert!(
        matches!(error, crate::login::LoginError::InvalidCargoCredentials { .. }),
        "unexpected error: {error:?}",
    );
    assert_toml_eq(
        &std::fs::read_to_string(&path).unwrap(),
        "[registry]\ntoken = \"old\"\n[registry]\n",
    );
}

#[test]
fn a_legacy_credentials_file_wins_over_credentials_toml() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("credentials"), "[registry]\ntoken = \"legacy\"\n").unwrap();
    record_cargo_login::<Host>(Some(dir.path()), "crates-io", "new").unwrap();
    assert_toml_eq(
        &std::fs::read_to_string(dir.path().join("credentials")).unwrap(),
        "[registry]\ntoken = \"new\"\n",
    );
    assert!(
        !dir.path()
            .join("credentials.toml")
            .exists(),
    );
}

#[test]
fn replacing_a_token_keeps_its_trailing_comment() {
    let text = "[registry]\ntoken = \"old\" # rotation note\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "[registry]\ntoken = \"new\" # rotation note\n",
    );
}

#[test]
fn replacing_a_token_keeps_the_comment_above_it() {
    let text = "[registry]\nuser = \"u\"\n# rotation note\ntoken = \"old\" # trailing\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "[registry]\nuser = \"u\"\n# rotation note\ntoken = \"new\" # trailing\n",
    );
}

#[test]
fn inserting_a_token_where_none_existed_writes_no_comment() {
    let text = "[registry]\nuser = \"me\"\n";
    assert_toml_eq(
        &upsert_credentials_token(text, "[registry]", "new").unwrap(),
        "[registry]\nuser = \"me\"\ntoken = \"new\"\n",
    );
}

#[test]
fn a_parse_error_does_not_quote_the_source_text() {
    let error = upsert_credentials_token(
        "[registry]\ntoken = \"secret-token\"\njunk\n",
        "[registry]",
        "new",
    )
    .unwrap_err();
    assert!(!error.contains("secret-token"), "leaked source text: {error}");
    assert!(error.contains("invalid TOML"), "not a parse error: {error}");
}

#[test]
fn record_cargo_login_takes_and_releases_the_credentials_lock() {
    let dir = tempfile::TempDir::new().unwrap();
    record_cargo_login::<Host>(Some(dir.path()), "acme", "tok").unwrap();
    // The lock lives beside the credential file it guards.
    let lock_path = dir.path().join("credentials.toml.lock");
    assert!(lock_path.exists());
    // The lock is released when the login returns: this acquisition and the
    // one the login held do not conflict.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&lock_path)
        .unwrap();
    pnpm_fs::lock_file(&file, pnpm_fs::LockMode::Exclusive).unwrap();
}

#[test]
fn record_cargo_login_creates_a_missing_cargo_home() {
    let dir = tempfile::TempDir::new().unwrap();
    let home = dir.path().join("cargo-home");
    record_cargo_login::<Host>(Some(&home), "acme", "tok").unwrap();
    assert_toml_eq(
        &std::fs::read_to_string(home.join("credentials.toml")).unwrap(),
        "[registries.acme]\ntoken = \"tok\"\n",
    );
}

#[test]
fn record_cargo_login_waits_for_a_concurrent_holder_of_the_lock() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("credentials.toml");
    std::fs::write(&path, "[registries.acme]\ntoken = \"old\"\n").unwrap();
    let lock_path = dir.path().join("credentials.toml.lock");
    let held = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    pnpm_fs::lock_file(&held, pnpm_fs::LockMode::Exclusive).unwrap();

    let (started, is_started) = std::sync::mpsc::channel::<()>();
    let dir_path = dir.path().to_path_buf();
    let login = std::thread::spawn(move || {
        started.send(()).unwrap();
        record_cargo_login::<Host>(Some(dir_path.as_path()), "acme", "new")
    });
    is_started.recv().expect("the login thread starts");
    // A login that ignored the lock would have replaced the whole file
    // within this wait; while the lock stays held, the token must be the
    // old one and the login must still be waiting.
    for _ in 0..50 {
        assert!(!login.is_finished(), "the login wrote through a held lock");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_toml_eq(
        &std::fs::read_to_string(&path).unwrap(),
        "[registries.acme]\ntoken = \"old\"\n",
    );
    drop(held);
    login.join().unwrap().unwrap();
    assert_toml_eq(
        &std::fs::read_to_string(&path).unwrap(),
        "[registries.acme]\ntoken = \"new\"\n",
    );
}
