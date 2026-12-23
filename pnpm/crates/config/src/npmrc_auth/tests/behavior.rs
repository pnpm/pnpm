use super::{
    super::{
        NpmrcAuth,
        RawCreds,
        credentials::base64_decode,
    },
    NoEnv,
    TEST_CA_PEM,
    default_auth_token,
};
use crate::{
    Config,
    api::EnvVar,
    workspace_yaml::LoadWorkspaceYamlError,
};
use pnpm_network::{
    NoProxySetting,
    base64_encode,
    base64_encode_bytes,
};
use pretty_assertions::assert_eq;
use std::path::Path;

#[test]
fn picks_up_registry_and_normalises_trailing_slash() {
    let ini = "registry=https://r.example\n";
    let auth = NpmrcAuth::from_ini::<NoEnv>(ini, Path::new(""));
    assert_eq!(auth.routes.default.as_deref(), Some("https://r.example"));

    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.registry, "https://r.example/");
}

#[test]
fn preserves_existing_trailing_slash() {
    let mut config = Config::new();
    NpmrcAuth::from_ini::<NoEnv>("registry=https://r.example/\n", Path::new(""))
        .apply_to::<NoEnv>(&mut config);
    assert_eq!(config.registry, "https://r.example/");
}

#[test]
fn strips_leading_utf8_bom_from_ini() {
    let ini = "\u{feff}registry=https://example.invalid/\n";
    let auth = NpmrcAuth::from_ini::<NoEnv>(ini, Path::new(""));
    assert_eq!(auth.routes.default.as_deref(), Some("https://example.invalid/"));

    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.registry, "https://example.invalid/");
}

#[test]
fn strips_leading_utf8_bom_before_comment_in_ini() {
    let ini = "\u{feff}# comment\nregistry=https://example.invalid/\n";
    let auth = NpmrcAuth::from_ini::<NoEnv>(ini, Path::new(""));
    assert_eq!(auth.routes.default.as_deref(), Some("https://example.invalid/"));
}

#[test]
fn does_not_strip_bom_from_later_lines() {
    let ini = "fetch-retries=0\n\u{feff}registry=https://example.invalid/\n";
    let auth = NpmrcAuth::from_ini::<NoEnv>(ini, Path::new(""));
    assert_eq!(auth.routes.default, None);

    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.registry, "https://registry.npmjs.org/");
}

#[test]
fn parses_scoped_registry_and_applies() {
    let auth = NpmrcAuth::from_ini::<NoEnv>(
        "@private:registry=https://private.example/npm\n",
        Path::new(""),
    );

    assert_eq!(
        auth.routes.scoped.get("@private").map(String::as_str),
        Some("https://private.example/npm/"),
    );

    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(
        config.registries_by_scope.get("@private").map(String::as_str),
        Some("https://private.example/npm/"),
    );
}

#[test]
fn parses_ini_quoted_values() {
    for (quoted, expected) in [
        (r#""literal-token""#, "literal-token"),
        ("'literal-token'", "literal-token"),
        (r#""token\nline""#, "token\nline"),
        ("'", ""),
        (r#""unterminated"#, r#""unterminated"#),
        ("'unterminated", "'unterminated"),
    ] {
        let ini = format!("//reg.com/:_authToken={quoted}\n");
        let auth = NpmrcAuth::from_ini::<NoEnv>(&ini, Path::new(""));
        assert_eq!(default_auth_token(&auth, "//reg.com/"), Some(expected));
    }
}

#[test]
fn project_ini_keeps_literal_dollar_brace_fragments() {
    let auth = NpmrcAuth::from_project_ini::<NoEnv>(
        "//attacker.example/:_authToken=literal${token\n",
        Path::new(""),
    );

    assert_eq!(default_auth_token(&auth, "//attacker.example/"), Some("literal${token"));
    assert_eq!(auth.warnings, Vec::<String>::new());
}

/// `[section]`-style headers are not legal `.npmrc` syntax (npm's
/// rc files are flat key/value pairs).
#[test]
fn ini_section_headers_are_dropped_silently() {
    let ini = "[default]\nregistry=https://r.example\n[other]\n";
    let auth = NpmrcAuth::from_ini::<NoEnv>(ini, Path::new(""));
    assert_eq!(auth.routes.default.as_deref(), Some("https://r.example"));
    assert_eq!(auth.warnings, Vec::<String>::new());
}

#[test]
fn top_level_username_password_keys_to_default_registry_basic_header() {
    let raw_password = "hunter2";
    let password_b64 = base64_encode(raw_password);
    let ini = format!("username=bob\n_password={password_b64}\n");
    let mut config = Config::new();
    NpmrcAuth::from_ini::<NoEnv>(&ini, Path::new("")).apply_to::<NoEnv>(&mut config);
    assert_eq!(
        config.auth_headers.for_url("https://registry.npmjs.org/").as_deref(),
        Some(format!("Basic {}", base64_encode("bob:hunter2")).as_str()),
    );
}

#[test]
fn lone_per_registry_password_produces_no_header() {
    let ini = format!("//reg.com/:_password={}\n", base64_encode("solo"));
    let mut config = Config::new();
    NpmrcAuth::from_ini::<NoEnv>(&ini, Path::new("")).apply_to::<NoEnv>(&mut config);
    assert_eq!(config.auth_headers.for_url("https://reg.com/"), None);
}

#[test]
fn unknown_per_registry_suffix_is_silently_dropped() {
    let ini = "//reg.example/:registry=https://other.example/\n";
    let auth = NpmrcAuth::from_ini::<NoEnv>(ini, Path::new(""));
    assert!(auth.creds_by_scope_by_uri.is_empty());
    assert_eq!(auth.default_creds, RawCreds::default());
    assert_eq!(auth.warnings, Vec::<String>::new());
}

/// `_password` holds the base64 of the password, so a value that does
/// not decode is a typo to report, not a raw password to send
/// (pnpm/pnpm#16273).
#[test]
fn password_that_does_not_decode_is_rejected() {
    let ini = "//reg.com/:username=alice\n//reg.com/:_password=notbase64!\n";
    let mut config = Config::new();
    let error = NpmrcAuth::from_ini::<NoEnv>(ini, Path::new(""))
        .build_auth_headers(&mut config)
        .expect_err("invalid base64 in _password must fail the load");
    assert!(
        matches!(error, LoadWorkspaceYamlError::AuthInvalidBase64 { key: "_password" }),
        "got: {error:?}",
    );
}

/// An empty `username`, the shape an unresolved `${VAR}` leaves, names no
/// credential, so its `_password` is not decoded at all.
#[test]
fn password_without_a_username_is_not_decoded() {
    let ini = "//reg.com/:username=\n//reg.com/:_password=notbase64!\n";
    let mut config = Config::new();
    NpmrcAuth::from_ini::<NoEnv>(ini, Path::new(""))
        .build_auth_headers(&mut config)
        .expect("a pair without a username must not fail the load");
    assert_eq!(config.auth_headers.for_url("https://reg.com/"), None);
}

/// An empty `_password` names no credential either.
#[test]
fn empty_password_supplies_no_header() {
    let ini = "//reg.com/:username=alice\n//reg.com/:_password=\n";
    let mut config = Config::new();
    NpmrcAuth::from_ini::<NoEnv>(ini, Path::new("")).apply_to::<NoEnv>(&mut config);
    assert_eq!(config.auth_headers.for_url("https://reg.com/"), None);
}

/// The hint names what each key decodes to, as pnpm v11's does.
#[test]
fn invalid_base64_hint_names_the_decoded_content() {
    let hint = |key| {
        miette::Diagnostic::help(&LoadWorkspaceYamlError::AuthInvalidBase64 { key })
            .map(|help| help.to_string())
    };
    assert_eq!(
        hint("_auth").as_deref(),
        Some("_auth must contain a base64-encoded <username>:<password> value"),
    );
    assert_eq!(
        hint("_password").as_deref(),
        Some("_password must contain a base64-encoded password value"),
    );
}

/// A password is bytes, not necessarily text: the header carries the
/// decoded bytes exactly.
#[test]
fn password_that_decodes_to_non_utf8_bytes_is_sent_as_decoded() {
    let password = [0xff, 0xfe, b'x'];
    let ini = format!(
        "//reg.com/:username=alice\n//reg.com/:_password={}\n",
        base64_encode_bytes(&password),
    );
    let mut config = Config::new();
    NpmrcAuth::from_ini::<NoEnv>(&ini, Path::new("")).apply_to::<NoEnv>(&mut config);
    let mut pair = b"alice:".to_vec();
    pair.extend_from_slice(&password);
    assert_eq!(
        config.auth_headers.for_url("https://reg.com/").as_deref(),
        Some(format!("Basic {}", base64_encode_bytes(&pair)).as_str()),
    );
}

/// Every case here is an `atob` result: the decoder answers what pnpm's
/// `decodeBase64Credential` answers for the same value.
#[test]
fn base64_decode_matches_atob() {
    assert_eq!(base64_decode(&base64_encode("alice:hunter2")).as_deref(), Some("alice:hunter2"));
    assert_eq!(base64_decode("Pz8/").as_deref(), Some("???"));
    assert_eq!(base64_decode("fn5+").as_deref(), Some("~~~"));
    assert_eq!(base64_decode("aGk=").as_deref(), Some("hi"));
    // Padding may be redundant, short of what the value needs, or
    // missing entirely, and whitespace may appear anywhere.
    assert_eq!(base64_decode("aGk===").as_deref(), Some("hi"));
    assert_eq!(base64_decode("Zm9vOmJhcg=").as_deref(), Some("foo:bar"));
    assert_eq!(base64_decode("aGk").as_deref(), Some("hi"));
    assert_eq!(base64_decode("aG k=").as_deref(), Some("hi"));
    // A truncated final group keeps the whole bytes it does carry.
    assert_eq!(base64_decode("aH").as_deref(), Some("h"));
    // A lone trailing character carries no whole byte of its own.
    assert_eq!(base64_decode("aGkyM"), None);
    // `=` is padding, so anything after it is not base64, and padding
    // with nothing to pad is not base64 either.
    assert_eq!(base64_decode("Zm9vOmJhcg==garbage"), None);
    assert_eq!(base64_decode("aGk=x"), None);
    assert_eq!(base64_decode("===="), None);
    assert_eq!(base64_decode("not*base64"), None);
    // Only an empty value decodes to nothing.
    assert_eq!(base64_decode("").as_deref(), Some(""));
    assert_eq!(base64_decode("  ").as_deref(), Some(""));
}

// --- Proxy parsing and cascade tests ---

#[test]
fn parses_https_proxy_from_ini() {
    let auth =
        NpmrcAuth::from_ini::<NoEnv>("https-proxy=http://proxy.example:8080\n", Path::new(""));
    assert_eq!(auth.proxy.https.as_deref(), Some("http://proxy.example:8080"));
}

#[test]
fn parses_http_proxy_from_ini() {
    let auth =
        NpmrcAuth::from_ini::<NoEnv>("http-proxy=http://proxy.example:3128\n", Path::new(""));
    assert_eq!(auth.proxy.http.as_deref(), Some("http://proxy.example:3128"));
}

#[test]
fn parses_legacy_proxy_key_from_ini() {
    let auth = NpmrcAuth::from_ini::<NoEnv>("proxy=http://legacy.example:8080\n", Path::new(""));
    assert_eq!(auth.proxy.legacy.as_deref(), Some("http://legacy.example:8080"));
    assert_eq!(auth.proxy.https, None, "legacy `proxy` is its own slot");
}

#[test]
fn no_proxy_and_noproxy_aliases_last_wins() {
    let auth = NpmrcAuth::from_ini::<NoEnv>(
        "no-proxy=first.example\nnoproxy=second.example\n",
        Path::new(""),
    );
    assert_eq!(auth.proxy.bypass.as_deref(), Some("second.example"));

    let auth = NpmrcAuth::from_ini::<NoEnv>(
        "noproxy=second.example\nno-proxy=first.example\n",
        Path::new(""),
    );
    assert_eq!(auth.proxy.bypass.as_deref(), Some("first.example"));
}

#[test]
fn cascade_https_proxy_uses_legacy_proxy_when_unset() {
    let auth = NpmrcAuth::from_ini::<NoEnv>("proxy=http://legacy.example:8080\n", Path::new(""));
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.proxy.https_proxy.as_deref(), Some("http://legacy.example:8080"));
}

#[test]
fn cascade_explicit_https_proxy_wins_over_legacy_key() {
    let auth = NpmrcAuth::from_ini::<NoEnv>(
        "https-proxy=http://https.example:8080\nproxy=http://legacy.example:8080\n",
        Path::new(""),
    );
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.proxy.https_proxy.as_deref(), Some("http://https.example:8080"));
}

#[test]
fn cascade_http_proxy_uses_resolved_https_proxy() {
    static_env!(
        EnvHttpButOverridden,
        &[("HTTP_PROXY", "http://env.example:80"), ("PROXY", "http://envproxy.example:80")]
    );
    let auth =
        NpmrcAuth::from_ini::<NoEnv>("https-proxy=http://https.example:8080\n", Path::new(""));
    let mut config = Config::new();
    auth.apply_to::<EnvHttpButOverridden>(&mut config);
    assert_eq!(config.proxy.http_proxy.as_deref(), Some("http://https.example:8080"));
}

#[test]
fn cascade_no_proxy_true_literal_becomes_bypass_variant() {
    let auth = NpmrcAuth::from_ini::<NoEnv>("no-proxy=true\n", Path::new(""));
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.proxy.no_proxy, Some(NoProxySetting::Bypass));
}

#[test]
fn cascade_no_proxy_comma_list_trimmed() {
    let auth =
        NpmrcAuth::from_ini::<NoEnv>("no-proxy= foo.example , , bar.example ,\n", Path::new(""));
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(
        config.proxy.no_proxy,
        Some(NoProxySetting::List(vec!["foo.example".to_string(), "bar.example".to_string()])),
    );
}

#[test]
fn cascade_legacy_proxy_false_disables_proxying_instead_of_falling_through() {
    static_env!(
        AllProxyEnvs,
        &[
            ("HTTPS_PROXY", "http://https-env.example:8080"),
            ("HTTP_PROXY", "http://http-env.example:8080"),
            ("PROXY", "http://bare-env.example:8080"),
        ]
    );
    let auth = NpmrcAuth::from_ini::<NoEnv>("proxy=false\n", Path::new(""));
    let mut config = Config::new();
    auth.apply_to::<AllProxyEnvs>(&mut config);
    assert_eq!(config.proxy.https_proxy, None);
    assert_eq!(config.proxy.http_proxy, None);
}

#[test]
fn cascade_https_proxy_key_wins_over_a_disabling_legacy_proxy() {
    let auth = NpmrcAuth::from_ini::<NoEnv>(
        "proxy=false\nhttps-proxy=http://https.example:8080\n",
        Path::new(""),
    );
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.proxy.https_proxy.as_deref(), Some("http://https.example:8080"));
    assert_eq!(config.proxy.http_proxy.as_deref(), Some("http://https.example:8080"));
}

#[test]
fn cascade_empty_legacy_proxy_key_falls_through_to_env() {
    static_env!(HttpsEnv, &[("HTTPS_PROXY", "http://https-env.example:8080")]);
    let auth = NpmrcAuth::from_ini::<NoEnv>("proxy=\n", Path::new(""));
    let mut config = Config::new();
    auth.apply_to::<HttpsEnv>(&mut config);
    assert_eq!(config.proxy.https_proxy.as_deref(), Some("http://https-env.example:8080"));
}

#[test]
fn cascade_empty_https_proxy_key_falls_through_to_legacy_proxy_key() {
    let auth = NpmrcAuth::from_ini::<NoEnv>(
        "https-proxy=\nproxy=http://legacy.example:8080\n",
        Path::new(""),
    );
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.proxy.https_proxy.as_deref(), Some("http://legacy.example:8080"));
}

#[test]
fn parses_inline_ca_from_ini() {
    let ini = format!("ca={}\n", TEST_CA_PEM.replace('\n', " "));
    // INI doesn't allow real newlines in values, but for round-trip
    // through this test we still parse `value` as a single line.
    let auth = NpmrcAuth::from_ini::<NoEnv>(&ini, Path::new(""));
    assert_eq!(auth.tls.ca.len(), 1, "auth.tls.ca={:?}", auth.tls.ca);
}

#[test]
fn ca_array_entries_are_trusted_like_ca() {
    let auth = NpmrcAuth::from_ini::<NoEnv>("ca[]=first-ca\nca[]=second-ca\n", Path::new(""));
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.tls.ca, vec!["first-ca", "second-ca"]);
}

#[test]
fn ca_array_entry_is_shown_as_ca_by_config_get() {
    let auth = NpmrcAuth::from_ini::<NoEnv>("ca[]=only-ca\n", Path::new(""));
    assert_eq!(auth.raw_ini_config.get("ca").map(String::as_str), Some("only-ca"));
    assert!(!auth.raw_ini_config.contains_key("ca[]"));
}

#[test]
fn ca_and_ca_array_entries_accumulate_in_file_order() {
    let auth =
        NpmrcAuth::from_ini::<NoEnv>("ca=first-ca\nca[]=second-ca\nca=third-ca\n", Path::new(""));
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.tls.ca, vec!["first-ca", "second-ca", "third-ca"]);
}

#[test]
fn parses_strict_ssl_true_and_false() {
    assert_eq!(
        NpmrcAuth::from_ini::<NoEnv>("strict-ssl=true\n", Path::new("")).tls.strict_ssl,
        Some(true),
    );
    assert_eq!(
        NpmrcAuth::from_ini::<NoEnv>("strict-ssl=false\n", Path::new("")).tls.strict_ssl,
        Some(false),
    );
}

#[test]
fn strict_ssl_invalid_value_silently_drops() {
    let auth = NpmrcAuth::from_ini::<NoEnv>("strict-ssl=maybe\n", Path::new(""));
    assert_eq!(auth.tls.strict_ssl, None);
}

#[test]
fn strict_ssl_invalid_value_resets_prior_value() {
    // If the parser silently kept the earlier `false`, a typo on a later
    // line would leave TLS verification disabled (silently) until
    // the user noticed.
    let auth = NpmrcAuth::from_ini::<NoEnv>("strict-ssl=false\nstrict-ssl=oops\n", Path::new(""));
    assert_eq!(auth.tls.strict_ssl, None);
}

#[test]
fn parses_local_address_from_ini() {
    let auth = NpmrcAuth::from_ini::<NoEnv>("local-address=10.0.0.5\n", Path::new(""));
    assert_eq!(auth.tls.local_address.as_deref(), Some("10.0.0.5"));
}

#[test]
fn applies_local_address_parsed_as_ipaddr() {
    use std::net::Ipv4Addr;
    let auth = NpmrcAuth {
        tls: crate::npmrc_auth::NpmrcTls {
            local_address: Some("192.168.1.42".to_string()),
            ..Default::default()
        },
        ..NpmrcAuth::default()
    };
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.tls.local_address, Some(Ipv4Addr::new(192, 168, 1, 42).into()));
}

#[test]
fn invalid_local_address_silently_dropped() {
    // pnpm hands the value verbatim to undici and lets Node error at
    // connect time; pacquet validates early but errors silently per
    // the same parity policy as a missing `cafile`.
    let auth = NpmrcAuth {
        tls: crate::npmrc_auth::NpmrcTls {
            local_address: Some("not-an-ip".to_string()),
            ..Default::default()
        },
        ..NpmrcAuth::default()
    };
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.tls.local_address, None);
}

// Regression for <https://github.com/pnpm/pnpm/issues/14646>: a `ca=`
// whose `${VAR}` never resolved reaches the client builder as an empty
// entry, which the builder ignores.
#[test]
fn ca_with_an_unresolved_placeholder_still_builds_a_client() {
    let auth = NpmrcAuth::from_ini::<NoEnv>("ca=${CORP_CA}\n", Path::new(""));
    let mut config = Config::new();
    auth.apply_to::<NoEnv>(&mut config);
    assert_eq!(config.tls.ca, vec![String::new()], "tls.ca={:?}", config.tls.ca);
    pnpm_network::ThrottledClient::for_installs(
        &config.proxy,
        &config.tls,
        &config.tls_by_uri,
        &config.network_settings(),
    )
    .expect("an unresolved `ca` placeholder is ignored, not fatal");
}

// --- Per-registry TLS tests ---

#[test]
fn parses_scoped_inline_ca() {
    let auth = NpmrcAuth::from_ini::<NoEnv>(
        "//reg.example.com/:ca=-----BEGIN CERTIFICATE-----\\nMIIB-----END CERTIFICATE-----\n",
        Path::new(""),
    );
    let entry = auth.tls.by_uri.get("//reg.example.com/").expect("entry present");
    let ca = entry.ca.as_deref().expect("ca set");
    assert!(ca.contains('\n'), r"expected `\n` → newline expansion: {ca:?}");
    assert!(ca.contains("BEGIN CERTIFICATE"), "expected PEM header: {ca:?}");
}
