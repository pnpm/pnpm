use super::{
    AuthHeaders,
    DEFAULT_REGISTRY_SCOPE,
    UpstreamRouteHook,
    base64_encode,
    hide_auth_information,
    nerf_dart,
    redact_and_sanitize,
    redact_and_sanitize_multiline,
    redact_npm_auth_key,
    redact_url_credentials,
    redact_url_for_display,
};
use crate::TokenHelperOutput;
use pretty_assertions::assert_eq;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{
            AtomicBool,
            AtomicUsize,
            Ordering,
        },
    },
    thread,
    time::{
        Duration,
        Instant,
    },
};

#[test]
fn registry_alias_does_not_change_outbound_credential_scope() {
    let mut headers = AuthHeaders::from_map(HashMap::from([(
        "//registry.npmjs.org/".to_string(),
        "Bearer canonical-secret".to_string(),
    )]));
    for url in ["https://registry.npmjs.com", "https://registry.npmjs.com/"] {
        assert_eq!(headers.for_url(url), None);
        assert_eq!(headers.for_url_with_package(url, Some("@org/pkg")), None);
    }
    headers.insert_url_header("https://registry.npmjs.com", "Bearer alias-secret".to_string());
    assert_eq!(
        headers.for_url("https://registry.npmjs.com/"),
        Some("Bearer alias-secret".to_string()),
    );
    assert_eq!(
        headers.for_url("https://registry.npmjs.org/"),
        Some("Bearer canonical-secret".to_string()),
    );
}

#[test]
fn secure_transport_restricts_all_credential_lookups_and_survives_cloning() {
    let mut headers = AuthHeaders::default().with_secure_transport();
    for host in ["registry.example", "127.0.0.1", "localhost", "[::1]", "[::ffff:127.0.0.2]"] {
        headers.insert_url_header(&format!("https://{host}/simple/"), "Basic secret".to_string());
    }
    for headers in [headers.clone(), headers] {
        for (url, allowed) in [
            ("https://registry.example/simple/pkg.whl", true),
            ("http://registry.example/simple/pkg.whl", false),
            ("http://user:secret@registry.example/simple/pkg.whl", false),
            ("http://127.0.0.1/simple/pkg.whl", true),
            ("http://localhost/simple/pkg.whl", true),
            ("http://[::1]/simple/pkg.whl", true),
            ("http://[::ffff:127.0.0.2]/simple/pkg.whl", true),
        ] {
            eprintln!("url={url}, allowed={allowed}");
            assert_eq!(headers.for_url(url).is_some(), allowed);
            assert_eq!(
                headers
                    .for_url_with_package(url, Some("python:alpha"))
                    .is_some(),
                allowed,
            );
        }
    }
}

fn token_helper_by_uri(uri: &str, command: &[&str]) -> HashMap<String, Vec<String>> {
    std::iter::once((
        uri.to_owned(),
        command
            .iter()
            .map(|part| (*part).to_owned())
            .collect::<Vec<String>>(),
    ))
    .collect()
}

#[test]
fn token_helper_is_executed_lazily_and_memoized() {
    // A `fn` runner can't capture, so count through a test-local static;
    // nextest runs each test in its own process, so it stays isolated.
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the signature is the one `with_token_helper_runner` takes"
    )]
    fn runner(command: &[String]) -> std::io::Result<TokenHelperOutput> {
        CALLS.fetch_add(1, Ordering::Relaxed);
        assert_eq!(command, ["helper", "--flag"]);
        Ok(TokenHelperOutput {
            success: true,
            stdout: "s3cr3t\n".to_owned(),
            stderr: String::new(),
        })
    }

    let auth = AuthHeaders::from_parts_with_token_helpers(
        HashMap::new(),
        HashMap::new(),
        token_helper_by_uri("//reg.com/", &["helper", "--flag"]),
        HashMap::new(),
    )
    .with_token_helper_runner(runner);

    // Constructing the map never runs the helper.
    assert_eq!(CALLS.load(Ordering::Relaxed), 0);
    assert_eq!(auth.for_url("https://reg.com/pkg"), Some("Bearer s3cr3t".to_owned()));
    // A second matching lookup reuses the memoized token.
    assert_eq!(auth.for_url("https://reg.com/other"), Some("Bearer s3cr3t".to_owned()));
    assert_eq!(CALLS.load(Ordering::Relaxed), 1);
}

#[test]
fn a_slow_token_helper_does_not_block_a_second_registry_lookup() {
    // The runner for `//slow.example/` spins until the `//fast.example/`
    // lookup has finished (or a generous deadline). If the resolution cache
    // lock were held across the subprocess, the fast lookup would block on
    // that lock, the flag would never flip, and the slow helper would run
    // for the full deadline, so the fast lookup completing promptly proves
    // the lock is released while a helper runs.
    static FAST_DONE: AtomicBool = AtomicBool::new(false);
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the signature is the one `with_token_helper_runner` takes"
    )]
    fn runner(command: &[String]) -> std::io::Result<TokenHelperOutput> {
        if command[0] == "slow" {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !FAST_DONE.load(Ordering::Acquire) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(TokenHelperOutput {
            success: true,
            stdout: format!("{}-token", command[0]),
            stderr: String::new(),
        })
    }

    let mut helpers = token_helper_by_uri("//slow.example/", &["slow"]);
    helpers.extend(token_helper_by_uri("//fast.example/", &["fast"]));
    let auth = Arc::new(
        AuthHeaders::from_parts_with_token_helpers(
            HashMap::new(),
            HashMap::new(),
            helpers,
            HashMap::new(),
        )
        .with_token_helper_runner(runner),
    );

    let slow_auth = Arc::clone(&auth);
    let slow = thread::spawn(move || slow_auth.for_url("https://slow.example/pkg"));

    let started = Instant::now();
    let fast = auth.for_url("https://fast.example/pkg");
    let fast_elapsed = started.elapsed();
    FAST_DONE.store(true, Ordering::Release);

    assert_eq!(fast, Some("Bearer fast-token".to_owned()));
    assert!(fast_elapsed < Duration::from_secs(5), "fast lookup blocked for {fast_elapsed:?}");
    assert_eq!(slow.join().expect("slow thread"), Some("Bearer slow-token".to_owned()));
}

#[test]
fn a_failing_token_helper_sends_no_credential_and_does_not_fall_back() {
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the signature is the one `with_token_helper_runner` takes"
    )]
    fn runner(_: &[String]) -> std::io::Result<TokenHelperOutput> {
        Ok(TokenHelperOutput { success: false, stdout: String::new(), stderr: "boom".to_owned() })
    }

    // A static token sits at the host root; a failing helper at the deeper
    // path prefix must NOT fall back to it, the most-specific key owns the
    // decision, exactly as a resolved helper would.
    let auth = AuthHeaders::from_parts_with_token_helpers(
        std::iter::once(("//reg.com/".to_owned(), "Bearer root-token".to_owned())).collect(),
        HashMap::new(),
        token_helper_by_uri("//reg.com/path/", &["helper"]),
        HashMap::new(),
    )
    .with_token_helper_runner(runner);

    assert_eq!(auth.for_url("https://reg.com/path/pkg"), None);
    // A request that doesn't match the helper prefix still gets the static token.
    assert_eq!(auth.for_url("https://reg.com/pkg"), Some("Bearer root-token".to_owned()));
}

#[test]
fn a_url_header_overlays_only_its_request_route() {
    let mut auth = AuthHeaders::from_creds_map([
        ("//cargo.example/".to_string(), "Bearer npm-token".to_string()),
        ("//npm.example/".to_string(), "Bearer keep-me".to_string()),
    ]);

    auth.insert_url_header("https://cargo.example/index", "cargo-token".to_string());

    assert_eq!(auth.for_url("https://cargo.example/index/crate"), Some("cargo-token".to_string()));
    assert_eq!(auth.for_url("https://cargo.example/other"), Some("Bearer npm-token".to_string()));
    assert_eq!(auth.for_url("https://npm.example/package"), Some("Bearer keep-me".to_string()));
}

/// Records every `(url, package)` it is asked about and answers with a
/// fixed header, so a test can assert the hook (not the client
/// credentials) drove the lookup.
#[derive(Default)]
struct RecordingHook {
    calls: AtomicUsize,
    answer: Option<String>,
}

impl UpstreamRouteHook for RecordingHook {
    fn authorize(&self, _url: &str, _package: Option<&str>) -> Option<String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.answer.clone()
    }
}

#[test]
fn route_hook_overrides_client_credentials() {
    let client_creds = AuthHeaders::from_map(
        std::iter::once(("//reg.com/".to_string(), "Bearer client-token".to_string())).collect(),
    );
    // Without a hook the client-forwarded token is returned.
    assert_eq!(
        client_creds.for_url("https://reg.com/pkg"),
        Some("Bearer client-token".to_string()),
    );

    let hook =
        Arc::new(RecordingHook { answer: Some("Bearer alias".to_string()), ..Default::default() });
    let hooked = client_creds.with_route_hook(Arc::clone(&hook) as Arc<dyn UpstreamRouteHook>);
    // With a hook the client token is ignored and the hook decides.
    assert_eq!(hooked.for_url("https://reg.com/pkg"), Some("Bearer alias".to_string()));
    assert_eq!(hook.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn record_route_drives_the_hook_without_a_fetch() {
    let hook =
        Arc::new(RecordingHook { answer: Some("Bearer alias".to_string()), ..Default::default() });
    let hooked =
        AuthHeaders::default().with_route_hook(Arc::clone(&hook) as Arc<dyn UpstreamRouteHook>);
    // A cache-served metadata pick records its route through the hook so a
    // server footprint stays complete, discarding the selected credential
    // because no request is sent.
    hooked.record_route("https://reg.com/@scope/pkg", Some("@scope/pkg"));
    assert_eq!(hook.calls.load(Ordering::Relaxed), 1);
}

#[test]
fn record_route_is_a_noop_without_a_hook() {
    // The CLI never installs a hook: a fetch that doesn't happen needs no
    // header and there is no footprint to record into. This must not panic
    // or otherwise touch the client-forwarded credentials.
    AuthHeaders::default().record_route("https://reg.com/pkg", None);
}

#[test]
fn route_hook_suppresses_inline_url_basic_auth() {
    // A bare `AuthHeaders` would synthesize a `Basic` header from inline
    // `user:pass@`; with a hook attached the inline credential must not
    // leak through, the hook (returning None here) owns the decision.
    let hook = Arc::new(RecordingHook::default());
    let hooked = AuthHeaders::default().with_route_hook(hook as Arc<dyn UpstreamRouteHook>);
    assert_eq!(hooked.for_url("https://user:pass@reg.com/pkg"), None);
}

#[test]
fn redact_url_credentials_strips_embedded_basic_auth() {
    assert_eq!(
        redact_url_credentials(
            "Failed to fetch metadata from https://user:pass@host/pkg: timed out"
        ),
        "Failed to fetch metadata from https://host/pkg: timed out",
    );
    // user-only userinfo (no password) is stripped too.
    assert_eq!(
        redact_url_credentials("got https://token@registry.example/foo"),
        "got https://registry.example/foo",
    );
    // A raw "@" inside the password is stripped up to the last "@" in the
    // authority, so the password tail can't leak.
    assert_eq!(
        redact_url_credentials("Failed to fetch metadata from https://user:p@ss@host/pkg: 403"),
        "Failed to fetch metadata from https://host/pkg: 403",
    );
    // An "@" in the path/query (after the authority) is preserved.
    assert_eq!(
        redact_url_credentials("got https://host/path?to=a@b"),
        "got https://host/path?to=a@b",
    );
    // A credential-free URL is left untouched.
    assert_eq!(
        redact_url_credentials("Failed to fetch metadata from https://host/pkg: timed out"),
        "Failed to fetch metadata from https://host/pkg: timed out",
    );
    // A bare "://" with no preceding scheme character is not treated as a URL
    // authority, so an "@" further along is preserved.
    assert_eq!(redact_url_credentials("a :// b@c"), "a :// b@c");
}

#[test]
fn redact_and_sanitize_strips_credentials_and_control_chars() {
    assert_eq!(redact_and_sanitize("https://user:pass@host/pkg\u{7}\r\n"), "https://host/pkg");
    // A clean URL is returned unchanged.
    assert_eq!(redact_and_sanitize("https://host/pkg"), "https://host/pkg");
    // A control character inside the userinfo must not break the redaction:
    // controls are stripped first, then credentials are redacted.
    assert_eq!(redact_and_sanitize("https://user:pass\r@host/x"), "https://host/x");
}

#[test]
fn redact_npm_auth_key_hides_protocol_relative_userinfo() {
    assert_eq!(
        redact_npm_auth_key("//user:password@registry.example/:_authToken"),
        "//registry.example/:_authToken",
    );
    let malformed = redact_npm_auth_key("//user:pa/ss@registry.example/:_authToken");
    assert_eq!(malformed, "[hidden]");
    assert_eq!(
        redact_npm_auth_key("//registry.example/:_authToken"),
        "//registry.example/:_authToken",
    );
    assert_eq!(
        redact_npm_auth_key("//registry.example/npm/@org:_authToken"),
        "//registry.example/npm/@org:_authToken",
    );
    assert_eq!(
        redact_npm_auth_key("//registry.example/:@org:_authToken"),
        "//registry.example/:@org:_authToken",
    );
    assert_eq!(
        redact_npm_auth_key("//localhost:4873/@org:_authToken"),
        "//localhost:4873/@org:_authToken",
    );
    let malformed_scoped = redact_npm_auth_key("//user:pa/ss/@registry.example/:_authToken");
    assert_eq!(malformed_scoped, "[hidden]");
    assert_eq!(redact_npm_auth_key("//user:pa/ss/:@org:_authToken"), "[hidden]");
    let malformed_later_userinfo =
        redact_npm_auth_key("//registry.example/:@scope/user:password@evil:_authToken");
    assert_eq!(malformed_later_userinfo, "[hidden]");
}

#[test]
fn redact_url_for_display_strips_secrets_and_control_chars() {
    assert_eq!(
        redact_url_for_display("https://user:pass@host/pkg?token=secret#fragment\u{1b}"),
        "https://host/pkg",
    );
    assert_eq!(redact_url_for_display("https://host/pkg#secret"), "https://host/pkg");
    assert_eq!(redact_url_for_display("https://host/pkg"), "https://host/pkg");
    assert_eq!(redact_url_for_display("https://user:pa?ss@host/pkg"), "[hidden]");
    assert_eq!(redact_url_for_display("https://user:pa#ss@host/pkg"), "[hidden]");
}

#[test]
fn hide_auth_information_keeps_the_scheme_and_masks_the_credential() {
    // A token long enough to recognize keeps four characters.
    assert_eq!(hide_auth_information("Bearer npm_0123456789abcdefghij"), "Bearer npm_[hidden]");
    // A short token could be guessed from a prefix, so none of it survives.
    assert_eq!(hide_auth_information("Bearer short-token"), "Bearer [hidden]");
    assert_eq!(hide_auth_information("Basic Zm9vOmJhcg=="), "Basic [hidden]");
    // No scheme to report, the whole value is a credential.
    assert_eq!(hide_auth_information("bare-token"), "[hidden]");
}

#[test]
fn hide_auth_information_strips_control_characters() {
    // The masked value is printed to the terminal, so escapes carried by an
    // untrusted `.npmrc` token must not survive masking.
    let masked = hide_auth_information("Bea\u{1b}[31mrer \u{1b}[0m0123456789abcdefghijk\r\n");
    dbg!(&masked);
    assert!(
        !masked.chars().any(char::is_control),
        "no control character may reach the terminal: {masked:?}",
    );
}

fn build(entries: &[(&str, &str)]) -> AuthHeaders {
    AuthHeaders::from_creds_map(
        entries
            .iter()
            .map(|(uri, value)| ((*uri).to_string(), (*value).to_string())),
    )
}

#[test]
fn nerf_dart_strips_protocol_query_fragment_and_filename() {
    assert_eq!(nerf_dart("https://reg.com/"), "//reg.com/");
    assert_eq!(nerf_dart("https://reg.com:8080/"), "//reg.com:8080/");
    assert_eq!(nerf_dart("https://reg.com/foo/-/foo-1.tgz"), "//reg.com/foo/-/");
    assert_eq!(
        nerf_dart("https://npm.pkg.github.com/pnpm/foo?token=x"),
        "//npm.pkg.github.com/pnpm/",
    );
    assert_eq!(nerf_dart("https://user:pw@reg.com/scoped/pkg"), "//reg.com/scoped/");
}

#[test]
fn base64_round_trip_matches_known_vectors() {
    // Sanity-check vectors from the pnpm test fixtures.
    assert_eq!(base64_encode("foobar:foobar"), "Zm9vYmFyOmZvb2Jhcg==");
    assert_eq!(base64_encode("user:pass"), "dXNlcjpwYXNz");
}

#[test]
fn matches_host_only_token() {
    let headers = build(&[("//reg.com/", "Bearer abc123")]);
    assert_eq!(headers.for_url("https://reg.com/").as_deref(), Some("Bearer abc123"));
    assert_eq!(
        headers.for_url("https://reg.com/foo/-/foo-1.0.0.tgz").as_deref(),
        Some("Bearer abc123"),
    );
    assert_eq!(headers.for_url("https://reg.io/foo/-/foo-1.0.0.tgz"), None);
}

#[test]
fn matches_path_scoped_token() {
    let headers = build(&[("//reg.com/", "Bearer abc123"), ("//reg.co/tarballs/", "Bearer xxx")]);
    assert_eq!(
        headers.for_url("https://reg.co/tarballs/foo/-/foo-1.0.0.tgz").as_deref(),
        Some("Bearer xxx"),
    );
}

#[test]
fn matches_explicit_port_token() {
    let headers = build(&[("//reg.gg:8888/", "Bearer 0000")]);
    assert_eq!(
        headers.for_url("https://reg.gg:8888/foo/-/foo-1.0.0.tgz").as_deref(),
        Some("Bearer 0000"),
    );
}

#[test]
fn default_https_port_strips_for_lookup() {
    let headers = build(&[("//reg.com/", "Bearer abc123")]);
    assert_eq!(headers.for_url("https://reg.com:443/").as_deref(), Some("Bearer abc123"));
    assert_eq!(headers.for_url("http://reg.com:80/").as_deref(), Some("Bearer abc123"));
}

#[test]
fn non_default_port_strips_for_fallback_lookup() {
    let headers = build(&[("//reg.com/", "Bearer abc123")]);
    assert_eq!(headers.for_url("https://reg.com:8080/").as_deref(), Some("Bearer abc123"));
}

#[test]
fn nerf_dart_strips_default_ports_when_keying() {
    assert_eq!(nerf_dart("https://reg.com:443/"), "//reg.com/");
    assert_eq!(nerf_dart("http://reg.com:80/"), "//reg.com/");
    assert_eq!(nerf_dart("https://reg.com:8080/"), "//reg.com:8080/");
}

#[test]
fn basic_auth_in_url_wins_over_token() {
    let headers = build(&[("//reg.com/", "Bearer abc123")]);
    let header = headers.for_url("https://user:secret@reg.com/").unwrap();
    assert_eq!(header, format!("Basic {}", base64_encode("user:secret")));
}

#[test]
fn basic_auth_works_without_settings() {
    let empty = AuthHeaders::default();
    assert_eq!(
        empty.for_url("https://user:secret@reg.io/"),
        Some(format!("Basic {}", base64_encode("user:secret"))),
    );
    assert_eq!(
        empty.for_url("https://user:@reg.io/"),
        Some(format!("Basic {}", base64_encode("user:"))),
    );
    assert_eq!(
        empty.for_url("https://user@reg.io/"),
        Some(format!("Basic {}", base64_encode("user:"))),
    );
}

#[test]
fn registry_with_pathname_matches_metadata_and_tarballs() {
    // GitHub Packages scope-registry example.
    let headers = build(&[("//npm.pkg.github.com/pnpm/", "Bearer abc123")]);
    assert_eq!(
        headers.for_url("https://npm.pkg.github.com/pnpm").as_deref(),
        Some("Bearer abc123"),
    );
    assert_eq!(
        headers.for_url("https://npm.pkg.github.com/pnpm/").as_deref(),
        Some("Bearer abc123"),
    );
    assert_eq!(
        headers.for_url("https://npm.pkg.github.com/pnpm/foo/-/foo-1.0.0.tgz").as_deref(),
        Some("Bearer abc123"),
    );
}

#[test]
fn package_scope_auth_wins_over_registry_auth() {
    let headers = build(&[
        ("//npm.pkg.github.com/", "Bearer registry-token"),
        ("//npm.pkg.github.com/:@orgA", "Bearer org-a-token"),
        ("//npm.pkg.github.com/:@orgB", "Bearer org-b-token"),
    ]);
    assert_eq!(
        headers
            .for_url_with_package("https://npm.pkg.github.com/", Some("@orgA/pkg"))
            .as_deref(),
        Some("Bearer org-a-token"),
    );
    assert_eq!(
        headers
            .for_url_with_package("https://npm.pkg.github.com/", Some("@orgB/pkg"))
            .as_deref(),
        Some("Bearer org-b-token"),
    );
    assert_eq!(
        headers
            .for_url_with_package("https://npm.pkg.github.com/", Some("@orgC/pkg"))
            .as_deref(),
        Some("Bearer registry-token"),
    );
    assert_eq!(
        headers
            .for_url_with_package("https://npm.pkg.github.com/", Some("pkg"))
            .as_deref(),
        Some("Bearer registry-token"),
    );
    assert_eq!(
        headers
            .for_url_with_package("https://npm.pkg.github.com/download/pkg.tgz", Some("@orgA/pkg"))
            .as_deref(),
        Some("Bearer org-a-token"),
    );
}

#[test]
fn slash_package_scope_auth_wins_over_registry_auth() {
    let headers = build(&[
        ("//npm.pkg.github.com/", "Bearer registry-token"),
        ("//npm.pkg.github.com/@orgA", "Bearer org-a-token"),
        ("//npm.pkg.github.com/@orgB/", "Bearer org-b-token"),
    ]);
    assert_eq!(
        headers
            .for_url_with_package("https://npm.pkg.github.com/", Some("@orgA/pkg"))
            .as_deref(),
        Some("Bearer org-a-token"),
    );
    assert_eq!(
        headers
            .for_url_with_package("https://npm.pkg.github.com/", Some("@orgB/pkg"))
            .as_deref(),
        Some("Bearer org-b-token"),
    );
}

#[test]
fn package_scope_auth_keeps_registry_path() {
    let headers = build(&[
        ("//reg.com/npm/", "Bearer registry-token"),
        ("//reg.com/npm/:@orgA", "Bearer org-a-token"),
    ]);
    assert_eq!(
        headers
            .for_url_with_package("https://reg.com/npm/", Some("@orgA/pkg"))
            .as_deref(),
        Some("Bearer org-a-token"),
    );
    assert_eq!(
        headers
            .for_url_with_package("https://reg.com/npm/pkg/-/pkg-1.0.0.tgz", Some("@orgA/pkg"))
            .as_deref(),
        Some("Bearer org-a-token"),
    );
    assert_eq!(
        headers
            .for_url_with_package("https://reg.com/npm/", Some("@orgB/pkg"))
            .as_deref(),
        Some("Bearer registry-token"),
    );
}

#[test]
fn entries_round_trip_package_scope_auth() {
    let headers = build(&[
        ("//npm.pkg.github.com/", "Bearer registry-token"),
        ("//npm.pkg.github.com/:@orgA", "Bearer org-a-token"),
        ("//reg.com/npm/:@orgA", "Bearer org-a-path-token"),
    ]);
    let by_scope = headers.to_by_scope();
    assert_eq!(
        by_scope
            .get("//npm.pkg.github.com/")
            .and_then(|scope_headers| scope_headers.get(DEFAULT_REGISTRY_SCOPE))
            .map(String::as_str),
        Some("Bearer registry-token"),
    );
    assert_eq!(
        by_scope
            .get("//npm.pkg.github.com/")
            .and_then(|scope_headers| scope_headers.get("@orgA"))
            .map(String::as_str),
        Some("Bearer org-a-token"),
    );
    assert_eq!(
        by_scope
            .get("//reg.com/npm/")
            .and_then(|scope_headers| scope_headers.get("@orgA"))
            .map(String::as_str),
        Some("Bearer org-a-path-token"),
    );

    let round_tripped = AuthHeaders::from_by_scope(by_scope);
    assert_eq!(
        round_tripped
            .for_url_with_package("https://reg.com/npm/pkg/-/pkg-1.0.0.tgz", Some("@orgA/pkg"))
            .as_deref(),
        Some("Bearer org-a-path-token"),
    );
}

#[test]
fn basic_auth_in_url_wins_over_package_scope_auth() {
    let headers = build(&[("//reg.com/:@orgA", "Bearer org-a-token")]);
    let header = headers
        .for_url_with_package("https://user:secret@reg.com/", Some("@orgA/pkg"))
        .unwrap();
    assert_eq!(header, format!("Basic {}", base64_encode("user:secret")));
}

/// A credential with no URI has no registry it was authored for, so it
/// is dropped rather than attached to whichever registry the config
/// happens to resolve to, repository config can move that registry.
#[test]
fn unkeyed_creds_are_dropped_rather_than_bound_to_the_default_registry() {
    let headers = build(&[("", "Bearer default-token"), ("//reg.com/", "Bearer scoped-token")]);
    assert_eq!(headers.for_url("https://registry.npmjs.org/"), None);
    assert_eq!(headers.for_url("https://reg.com/pkg").as_deref(), Some("Bearer scoped-token"));
}

/// Keys are canonicalized as they are collected, so a caller's
/// trailing-slash-less spelling reaches the same slot as the canonical
/// one instead of surviving as a second entry that races with it.
#[test]
fn a_key_without_its_trailing_slash_lands_on_the_canonical_uri() {
    let headers = build(&[("//reg.com", "Bearer token")]);
    assert_eq!(headers.for_url("https://reg.com/pkg").as_deref(), Some("Bearer token"));
}

#[test]
fn registry_with_pathname_matches_with_explicit_port() {
    let headers = build(&[("//custom.domain.com/artifactory/api/npm/npm-virtual/", "Bearer xyz")]);
    assert_eq!(
        headers
            .for_url("https://custom.domain.com:443/artifactory/api/npm/npm-virtual/")
            .as_deref(),
        Some("Bearer xyz"),
    );
    assert_eq!(
        headers
            .for_url(
                "https://custom.domain.com:443/artifactory/api/npm/npm-virtual/@platform/device-utils/-/@platform/device-utils-1.0.0.tgz",
            )
            .as_deref(),
        Some("Bearer xyz"),
    );
    assert_eq!(
        headers.for_url("https://custom.domain.com:443/artifactory/api/npm/").as_deref(),
        None,
    );
}

#[test]
fn returns_none_for_unmatched_url_in_empty_map() {
    let headers = AuthHeaders::default();
    assert!(headers.is_empty());
    assert_eq!(headers.for_url("http://reg.com"), None);
}

#[test]
fn secure_lookup_rejects_plain_http_but_allows_loopback() {
    let headers = build(&[
        ("//reg.com/", "Bearer remote"),
        ("//127.0.0.1/", "Bearer local"),
        ("//[::1]/", "Bearer ipv6-local"),
    ]);
    assert!(!headers.is_empty());
    assert_eq!(headers.for_secure_url("http://reg.com/pkg"), None);
    let remote = headers.for_secure_url("https://reg.com/pkg");
    assert_eq!(remote.as_deref(), Some("Bearer remote"));
    let local = headers.for_secure_url("http://127.0.0.1/pkg");
    assert_eq!(local.as_deref(), Some("Bearer local"));
    let ipv6_local = headers.for_secure_url("http://[::1]:4873/pkg");
    assert_eq!(ipv6_local.as_deref(), Some("Bearer ipv6-local"));
}

#[test]
fn classifies_urls_that_are_secure_for_credentials() {
    assert!(super::is_url_secure_for_credentials("https://reg.example/pkg"));
    assert!(super::is_url_secure_for_credentials("http://localhost:4873/pkg"));
    assert!(super::is_url_secure_for_credentials("http://127.0.0.1/pkg"));
    assert!(!super::is_url_secure_for_credentials("http://reg.example/pkg"));
    assert!(!super::is_url_secure_for_credentials("ftp://localhost/pkg"));
    assert!(!super::is_url_secure_for_credentials("ws://127.0.0.1/pkg"));
    assert!(!super::is_url_secure_for_credentials("not a url"));
}

/// Specifically exercises the trailing-slash-append branch in
/// [`AuthHeaders::for_url`]: the URL ends without a `/` *and*
/// names a path segment (`/scope`). Without the append,
/// [`nerf_dart`] would drop the segment and miss the token; with
/// it, the lookup walks `//reg.com/scope/`.
#[test]
fn slash_append_branch_lets_path_segment_match() {
    let headers = build(&[("//reg.com/scope/", "Bearer scoped")]);
    assert_eq!(headers.for_url("https://reg.com/scope").as_deref(), Some("Bearer scoped"));
}

/// Hits the `None => return String::new()` branch of [`nerf_dart`]
/// (and the `?` short-circuit in [`ParsedUrl::parse`]).
#[test]
fn nerf_dart_returns_empty_for_malformed_url() {
    assert_eq!(nerf_dart("not-a-url"), "");
    assert_eq!(nerf_dart(""), "");
    let headers = build(&[("//reg.com/", "Bearer abc123")]);
    assert_eq!(headers.for_url("not-a-url"), None);
}

/// Hits the no-path-separator branch (`None => (rest, "")`) inside
/// [`ParsedUrl::parse`]: the URL has no `/` after the authority.
/// The parsed `path` is an empty string, so [`nerf_dart`] should
/// produce `//host/`.
#[test]
fn nerf_dart_handles_url_with_no_path_separator() {
    assert_eq!(nerf_dart("https://reg.com"), "//reg.com/");
    assert_eq!(nerf_dart("https://reg.com:8080"), "//reg.com:8080/");
}

/// Hits the `user.is_empty() && pass.is_empty()` short-circuit in
/// [`ParsedUrl::basic_auth_header`]: a URL whose authority parses
/// as `@host` must not produce a `Basic ` header.
#[test]
fn empty_user_info_returns_no_basic_header() {
    let empty = AuthHeaders::default();
    assert_eq!(empty.for_url("https://@reg.com/"), None);
}

#[test]
fn redact_and_sanitize_multiline_keeps_line_breaks() {
    assert_eq!(
        redact_and_sanitize_multiline("cloning https://user:pass@host/x.git\r\nfailed"),
        "cloning https://host/x.git\nfailed",
    );
}

#[test]
fn redact_and_sanitize_multiline_collapses_when_a_newline_splits_credentials() {
    // Redacting each line on its own would leave "user:pass" readable, so the
    // collapsed form wins over the more readable one.
    let redacted = redact_and_sanitize_multiline("url: https://user:pass\n@host/x.git\nfailed");
    dbg!(&redacted);
    assert!(!redacted.contains("user:pass"), "{redacted}");
    assert_eq!(redacted, redact_and_sanitize("url: https://user:pass\n@host/x.git\nfailed"));
}

#[test]
fn redirect_keeps_authorization_only_on_the_same_origin() {
    let headers = AuthHeaders::from_creds_map([
        ("//registry.example/team/".to_owned(), "Bearer fixture".to_owned()),
        ("//registry.example/other/".to_owned(), "Bearer other".to_owned()),
    ]);
    let url = "https://registry.example/team/archive";
    for authorize in [
        Box::new(package_request_auth(&headers, url)) as Box<dyn Fn(&str) -> Option<String>>,
        Box::new(headers.tarball_authorization(url, "alpha")),
    ] {
        for same_origin in [
            url,
            "https://registry.example/team/file",
            "https://registry.example/files/archive?download=1",
            "https://registry.example/other/archive",
        ] {
            assert_eq!(authorize(same_origin).as_deref(), Some("Bearer fixture"), "{same_origin}");
        }
        for other_origin in [
            "https://cdn.registry.example/team/archive",
            "http://registry.example/team/archive",
            "https://registry.example:8080/team/archive",
            "not a url",
        ] {
            assert_eq!(authorize(other_origin), None, "{other_origin}");
        }
    }
}

fn package_request_auth<'a>(
    headers: &'a AuthHeaders,
    start: &'a str,
) -> impl Fn(&str) -> Option<String> + 'a {
    crate::redirect_auth(start, |url| headers.for_url(url), crate::RedirectScope::of(start))
}

#[test]
fn cleartext_redirect_keeps_authorization_only_within_its_selection() {
    let headers = AuthHeaders::from_creds_map([(
        "//registry.example/team/".to_owned(),
        "Bearer fixture".to_owned(),
    )]);
    let authorize = package_request_auth(&headers, "http://registry.example/team/pkg");
    assert_eq!(authorize("http://registry.example/team/other").as_deref(), Some("Bearer fixture"));
    assert_eq!(authorize("http://registry.example/downloads/pkg"), None);

    let with_userinfo = "http://user:fixture@registry.example/pkg";
    let authorize = package_request_auth(&headers, with_userinfo);
    assert!(authorize(with_userinfo).is_some());
    assert_eq!(authorize("http://registry.example/pkg"), None);
}

#[test]
fn redirect_without_initial_authorization_stays_anonymous() {
    let headers = AuthHeaders::from_creds_map([(
        "//registry.example/team/".to_owned(),
        "Bearer fixture".to_owned(),
    )]);
    let authorize =
        headers.tarball_authorization("https://registry.example/public/pkg.tgz", "alpha");
    assert_eq!(authorize("https://registry.example/team/pkg.tgz"), None);
}

#[test]
fn route_hook_decides_each_same_origin_redirect() {
    struct TeamOnly;
    impl UpstreamRouteHook for TeamOnly {
        fn authorize(&self, url: &str, _package: Option<&str>) -> Option<String> {
            url.contains("/team/").then(|| "Bearer team".to_owned())
        }
    }

    let auth = AuthHeaders::default().with_route_hook(Arc::new(TeamOnly));
    let authorize = auth.tarball_authorization("https://reg.com/team/pkg.tgz", "alpha");
    assert_eq!(authorize("https://reg.com/team/other.tgz").as_deref(), Some("Bearer team"));
    assert_eq!(authorize("https://reg.com/public/pkg.tgz"), None);
}

#[test]
fn http_tarball_redirects_stay_inside_the_registry_path() {
    let auth = AuthHeaders::from_creds_map([(
        "//registry.example/simple/".to_owned(),
        "Bearer fixture".to_owned(),
    )])
    .with_http_tarball_registries(&["http://registry.example/simple/".to_owned()]);
    let authorize = auth.tarball_authorization("http://registry.example/simple/pkg.tgz", "alpha");
    assert_eq!(
        authorize("http://registry.example/simple/other.tgz").as_deref(),
        Some("Bearer fixture"),
    );
    assert_eq!(authorize("http://registry.example/downloads/pkg.tgz"), None);
}

#[test]
fn insecure_userinfo_is_removed_before_building_requests() {
    for (input, expected) in [
        ("http://user:fixture@registry.example/pkg?x=1", "http://registry.example/pkg?x=1"),
        ("https://user:fixture@registry.example/pkg", "https://user:fixture@registry.example/pkg"),
        ("http://user:fixture@localhost/pkg", "http://user:fixture@localhost/pkg"),
        ("http://registry.example/@scope/pkg", "http://registry.example/@scope/pkg"),
    ] {
        let mut url = input.to_string();
        super::strip_insecure_url_credentials(&mut url);
        assert_eq!(url, expected);
    }
}
