use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc,
        Mutex,
    },
};

use pnpm_network::{
    MetadataCacheScope,
    UpstreamRouteHook,
};
use reqwest::header::{
    AUTHORIZATION,
    HeaderMap,
    HeaderValue,
};

use super::{
    Footprint,
    PrivateAccessDescriptor,
    RouteClass,
    RouteContext,
    RouteHook,
};
use pnpr_config::{
    Config,
    PublicRoute,
    UpstreamConfig,
};
use pnpr_fixtures::MockConfigPresets;
use pnpr_policy::{
    AccessList,
    Identity,
    RuleOverride,
};

fn base_config() -> Config {
    Config::proxy("127.0.0.1:7677".parse::<SocketAddr>().unwrap(), PathBuf::from("/tmp/pnpr-route"))
}

fn anon() -> Identity {
    Identity::Anonymous
}

fn user(name: &str) -> Identity {
    Identity::user(name)
}

#[test]
fn strip_url_credentials_removes_inline_userinfo() {
    use super::strip_url_credentials;
    assert_eq!(
        strip_url_credentials("https://user:pass@cdn.example/acme-1.0.0.tgz"),
        "https://cdn.example/acme-1.0.0.tgz",
    );
    assert_eq!(
        strip_url_credentials("https://token@cdn.example/x.tgz?a=1"),
        "https://cdn.example/x.tgz?a=1",
    );
    // No userinfo / no scheme: returned unchanged.
    assert_eq!(
        strip_url_credentials("https://registry.npmjs.org/acme/-/acme-1.0.0.tgz"),
        "https://registry.npmjs.org/acme/-/acme-1.0.0.tgz",
    );
    assert_eq!(strip_url_credentials("^1.0.0"), "^1.0.0");
}

#[test]
fn url_has_inline_credentials_allows_bare_ssh_usernames() {
    use super::url_has_inline_credentials;
    // An ssh login username is transport addressing, not a credential.
    assert!(!url_has_inline_credentials("git+ssh://git@github.com/org/repo.git"));
    assert!(!url_has_inline_credentials("ssh://git@github.com/org/repo.git"));
    // Schemes match case-insensitively, and a password still counts.
    assert!(!url_has_inline_credentials("GIT+SSH://git@github.com/org/repo.git"));
    assert!(url_has_inline_credentials("SSH://user:pass@github.com/org/repo.git"));
    // A password is a credential on every scheme, ssh included.
    assert!(url_has_inline_credentials("git+ssh://user:pass@github.com/org/repo.git"));
    assert!(url_has_inline_credentials("ssh://user:pass@github.com/org/repo.git"));
    // On non-ssh schemes even a bare username is rejected.
    assert!(url_has_inline_credentials("https://token@cdn.example/x.tgz"));
    assert!(url_has_inline_credentials("https://user:pass@cdn.example/x.tgz"));
    assert!(!url_has_inline_credentials("https://cdn.example/x.tgz"));
    assert!(!url_has_inline_credentials("^1.0.0"));
}

#[test]
fn sanitize_registry_tarball_url_drops_userinfo_query_and_fragment() {
    use super::sanitize_registry_tarball_url;
    // A presigned/tokenized upstream URL loses its token.
    assert_eq!(
        sanitize_registry_tarball_url(
            "https://cdn.example/acme-1.0.0.tgz?X-Amz-Signature=secret&token=abc",
        ),
        "https://cdn.example/acme-1.0.0.tgz",
    );
    assert_eq!(
        sanitize_registry_tarball_url("https://user:pass@cdn.example/x.tgz#frag"),
        "https://cdn.example/x.tgz",
    );
    // A clean canonical npm URL is unchanged.
    assert_eq!(
        sanitize_registry_tarball_url("https://registry.npmjs.org/acme/-/acme-1.0.0.tgz"),
        "https://registry.npmjs.org/acme/-/acme-1.0.0.tgz",
    );
}

#[test]
fn hmac_sha256_matches_rfc4231_case1() {
    // RFC 4231 test case 1: 20-byte 0x0b key, "Hi There".
    let mac = super::footprint::hmac_sha256(&[0x0b; 20], b"Hi There");
    assert_eq!(
        super::footprint::hex(&mac),
        "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
    );
}

#[test]
fn headers_credential_digest_covers_all_headers_order_independently() {
    use super::headers_credential_digest;

    // Order of insertion must not change the digest.
    let mut auth_first = HeaderMap::new();
    auth_first.insert(AUTHORIZATION, HeaderValue::from_static("Bearer tok"));
    auth_first.insert("x-api-key", HeaderValue::from_static("k1"));
    let mut custom_first = HeaderMap::new();
    custom_first.insert("x-api-key", HeaderValue::from_static("k1"));
    custom_first.insert(AUTHORIZATION, HeaderValue::from_static("Bearer tok"));
    assert_eq!(headers_credential_digest(&auth_first), headers_credential_digest(&custom_first));

    // Rotating a credential carried in a *custom* header re-keys the namespace,
    // even though `Authorization` alone would look unchanged.
    let mut rotated = HeaderMap::new();
    rotated.insert("x-api-key", HeaderValue::from_static("k2"));
    let mut original = HeaderMap::new();
    original.insert("x-api-key", HeaderValue::from_static("k1"));
    assert_ne!(headers_credential_digest(&original), headers_credential_digest(&rotated));

    // An empty header set is stable but distinct from any credentialed one.
    assert_ne!(headers_credential_digest(&HeaderMap::new()), headers_credential_digest(&original));
}

#[test]
fn npmjs_host_is_public_including_scoped() {
    let context = RouteContext::from_config(&base_config());
    assert_eq!(
        context.classify(&user("alice"), "https://registry.npmjs.org/lodash", Some("lodash")),
        RouteClass::Public,
    );
    // The npmjs host is public at the host level: an anonymous fetch returns
    // only public content (a private scoped package 404s), so a scoped npmjs
    // name resolves as public and globally shareable too.
    assert_eq!(
        context.classify(
            &user("alice"),
            "https://registry.npmjs.org/@babel%2fcore",
            Some("@babel/core"),
        ),
        RouteClass::Public,
    );
}

#[test]
fn allows_registry_is_a_default_deny_allowlist() {
    let mut config = base_config();
    config.routing.upstreams.insert(
        "corp".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    config.routing.route_policy.public.push(PublicRoute {
        registry: Some("https://public.mirror.example/".to_string()),
        package: None,
    });
    let context = RouteContext::from_config(&config);

    // Allowed: the built-in npm host, a declared public route, an upstream
    // origin, and pnpr's own origin (its `/~<name>/` endpoints).
    assert!(context.allows_registry("https://registry.npmjs.org/"));
    assert!(context.allows_registry("https://public.mirror.example/@scope/pkg"));
    assert!(context.allows_registry("https://npm.corp.example/@acme/widget"));
    assert!(context.allows_registry(&format!("{}/~corp/@acme/widget", config.http.public_url())));

    // Rejected: cloud instance metadata and any other off-allowlist host.
    assert!(!context.allows_registry("http://169.254.169.254/"));
    assert!(!context.allows_registry("https://evil.example/"));
    assert!(!context.allows_registry("not a url"));

    // Rejected: a `..` segment that could escape a path-scoped prefix match
    // (here pnpr's own `/~corp/` endpoint prefix) onto a sibling path.
    assert!(!context.allows_registry(&format!("{}/~corp/../admin", config.http.public_url())));
    assert!(!context.allows_registry("https://npm.corp.example/../etc"));
    for path in [r"npm\~corp/widget", "npm/~co\trp/widget", "npm/~co\nrp/widget"] {
        assert!(!context.allows_registry(&format!("{}/{path}", config.http.public_url())));
    }

    assert!(!context.allows_registry(&format!(
        "{}/npm/~denied/%2e%2e/~corp/widget",
        config.http.public_url()
    )));

    // Rejected: `file:` URLs, even when their authority matches an allowlisted
    // `localhost` origin.
    let mut localhost_config = base_config();
    localhost_config.http.public_url = Some("http://localhost/".to_string());
    localhost_config.routing.route_policy.public.push(PublicRoute {
        registry: Some("http://localhost/".to_string()),
        package: None,
    });
    let localhost_context = RouteContext::from_config(&localhost_config);
    assert!(!localhost_context.allows_registry("file://localhost/tmp/repo"));
    assert!(!localhost_context.allows_fetch("FILE://localhost/tmp/repo"));
}

#[test]
fn the_builtin_npmjs_route_is_always_allowlisted_and_public() {
    // Even a deployment that declares no upstreams and no public routes still
    // resolves from the official npm registry: it's a built-in public route.
    let mut config = base_config();
    config.routing.upstreams.clear();
    let context = RouteContext::from_config(&config);

    assert!(context.allows_registry("https://registry.npmjs.org/lodash"));
    assert_eq!(
        context.classify(&user("alice"), "https://registry.npmjs.org/lodash", Some("lodash")),
        RouteClass::Public,
    );
    // Host-level: scoped npmjs names are public too.
    assert_eq!(
        context.classify(
            &user("alice"),
            "https://registry.npmjs.org/@babel%2fcore",
            Some("@babel/core"),
        ),
        RouteClass::Public,
    );
}

/// pnpm resolves the `@jsr` scope through npm.jsr.io with no configuration at
/// all, so a graph holding a JSR dependency has to resolve through a default
/// server too. See <https://github.com/pnpm/pnpm/issues/14649>.
#[test]
fn the_builtin_jsr_route_is_always_allowlisted_and_public() {
    let mut config = base_config();
    config.routing.upstreams.clear();
    let context = RouteContext::from_config(&config);

    assert!(context.allows_registry("https://npm.jsr.io/@jsr%2fstd__csv"));
    assert_eq!(
        context.classify(
            &user("alice"),
            "https://npm.jsr.io/@jsr%2fstd__csv",
            Some("@jsr/std__csv"),
        ),
        RouteClass::Public,
    );
    assert!(context.allows_registry("https://npm.jsr.io/~/11/@jsr/std__csv/1.0.6.tgz"));
}

/// Every redirect hop is re-checked against this allowlist, so admitting
/// cleartext on a built-in host would admit a downgrade to it.
#[test]
fn the_builtin_routes_admit_https_only() {
    let mut config = base_config();
    config.routing.upstreams.clear();
    let context = RouteContext::from_config(&config);

    assert!(!context.allows_registry("http://registry.npmjs.org/lodash"));
    assert!(!context.allows_registry("http://npm.jsr.io/@jsr%2fstd__csv"));
    // Schemes are case-insensitive, so only the transport is being refused.
    assert!(context.allows_registry("HTTPS://npm.jsr.io/@jsr%2fstd__csv"));
}

/// An operator declares the scheme their own route is reached over, which on
/// an internal network is legitimately plain HTTP.
#[test]
fn an_operator_declared_http_route_is_allowlisted() {
    let mut config = base_config();
    config.routing.upstreams.clear();
    config.routing.route_policy.public.push(PublicRoute {
        registry: Some("http://npm.internal.example/".to_string()),
        package: None,
    });
    let context = RouteContext::from_config(&config);

    assert!(context.allows_registry("http://npm.internal.example/lodash"));
}

#[test]
fn custom_registry_is_off_allowlist_until_declared_public() {
    let mut config = base_config();
    let context = RouteContext::from_config(&config);
    assert!(!context.allows_registry("https://custom.registry.example/lodash"));

    config.routing.route_policy.public.push(PublicRoute {
        registry: Some("https://custom.registry.example/".to_string()),
        package: None,
    });
    let context = RouteContext::from_config(&config);
    assert!(context.allows_registry("https://custom.registry.example/lodash"));
    assert_eq!(
        context.classify(&user("alice"), "https://custom.registry.example/lodash", Some("lodash"),),
        RouteClass::Public,
    );
}

#[test]
fn operator_declared_public_route_matches_scope() {
    let mut config = base_config();
    config.routing.route_policy.public.push(PublicRoute {
        registry: Some("https://registry.npmjs.org/".to_string()),
        package: Some("@babel/*".to_string()),
    });
    let context = RouteContext::from_config(&config);
    assert_eq!(
        context.classify(&anon(), "https://registry.npmjs.org/@babel%2fcore", Some("@babel/core")),
        RouteClass::Public,
    );
}

#[test]
fn public_route_with_an_invalid_field_fails_closed_instead_of_matching_all() {
    // A typo'd registry URL must not collapse to a match-any public rule
    // that would classify a private registry's packages as Public.
    let mut config = base_config();
    config.routing.upstreams.clear();
    config.routing.route_policy.public.push(PublicRoute {
        registry: Some("not a url".to_string()),
        package: Some("@public/*".to_string()),
    });
    let context = RouteContext::from_config(&config);
    assert_eq!(
        context.classify(&anon(), "https://npm.corp.example/@secret%2fpkg", Some("@secret/pkg")),
        RouteClass::Public,
        "the dropped rule leaves classification to the anonymous fall-through, not a match-all",
    );
    // The dropped rule contributes nothing to the allowlist either, so the
    // private registry is rejected at the request boundary.
    assert!(!context.allows_registry("https://npm.corp.example/@secret/pkg"));

    // An invalid package glob drops the rule the same way.
    let mut config = base_config();
    config.routing.upstreams.clear();
    config.routing.route_policy.public.push(PublicRoute {
        registry: Some("https://npm.corp.example/".to_string()),
        package: Some("[".to_string()),
    });
    let context = RouteContext::from_config(&config);
    assert!(!context.allows_registry("https://npm.corp.example/@secret/pkg"));
}

#[test]
fn validation_refuses_a_public_route_with_an_invalid_field() {
    for (registry, package) in [("not a url", "@public/*"), ("https://npm.corp.example/", "[")] {
        let mut config = base_config();
        config.routing.route_policy.public.push(PublicRoute {
            registry: Some(registry.to_string()),
            package: Some(package.to_string()),
        });
        let err = super::validate_public_routes(&config.routing.route_policy).unwrap_err();
        assert!(err.contains("routes.public"), "{err}");
    }
    let mut config = base_config();
    config.routing.route_policy.public.push(PublicRoute {
        registry: Some("https://npm.corp.example/".to_string()),
        package: Some("@public/*".to_string()),
    });
    super::validate_public_routes(&config.routing.route_policy).unwrap();
}

/// The standard bearer token every test upstream uses, and the credential digest
/// it produces, what a `RouteClass::Proxied` / `PrivateAccessDescriptor::Alias`
/// for such an upstream carries.
const UPSTREAM_TOKEN: &str = "Bearer upstream-secret";

fn corp_credential() -> String {
    super::headers_credential_digest(&HeaderMap::from_iter([(
        AUTHORIZATION,
        HeaderValue::from_static(UPSTREAM_TOKEN),
    )]))
}

/// A *different* credential digest, standing in for the same upstream after its
/// upstream credential has been rotated.
fn rotated_credential() -> String {
    super::headers_credential_digest(&HeaderMap::from_iter([(
        AUTHORIZATION,
        HeaderValue::from_static("Bearer rotated-secret"),
    )]))
}

fn upstream_with_access(registry: &str, access: &str) -> UpstreamConfig {
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, HeaderValue::from_static(UPSTREAM_TOKEN));
    let mut upstream = UpstreamConfig::with_defaults(registry.to_string(), headers);
    upstream.set_access(AccessList::from_tokens([access]));
    upstream
}

#[test]
fn a_fetch_keeps_its_package_when_readers_differ_between_packages() {
    use pnpr_policy::{
        Action,
        Grant,
        GrantSpec,
    };
    use pnpr_registry::Ecosystem;

    let grant = |name: &str, include: &[&str], subject: &str| {
        let spec = GrantSpec {
            name: name.to_string(),
            include: include
                .iter()
                .map(ToString::to_string)
                .collect(),
            exclude: Vec::new(),
            subjects: vec![
                (subject.to_string(), Action::Read),
                (subject.to_string(), Action::Cache),
            ],
        };
        Grant::compile(&spec, Ecosystem::Npm).expect("test grant compiles")
    };
    let mut config = base_config();
    let upstream = upstream_with_access("https://npm.corp.example/", "alice");
    // Alice reads everything and bob one package, so a resolution alice
    // cached for another package must not replay for bob.
    upstream.rules.set_grants(vec![
        grant("everything", &[], "alice"),
        grant("one", &["@corp/allowed"], "bob"),
    ]);
    config.routing.upstreams.insert("corp".to_string(), upstream);
    let context = Arc::new(RouteContext::from_config(&config));

    assert_eq!(
        context.alias_package_qualifier("corp", Some("@corp/secret")),
        Some("@corp/secret".to_string()),
    );
    // A descriptor recorded without a package, before readers differed,
    // names no package to check and does not replay.
    let unqualified = PrivateAccessDescriptor::Alias {
        alias: "corp".to_string(),
        credential_digest: corp_credential(),
        package: None,
    };
    assert!(!context.allows_descriptor(&user("alice"), &unqualified));

    // What alice resolved replays for her and not for bob.
    let footprint = Arc::new(Mutex::new(Footprint::default()));
    let hook = RouteHook::new(
        Arc::clone(&context),
        user("alice"),
        Arc::clone(&footprint),
        Arc::from(b"secret".as_slice()),
    );
    let secret = "https://npm.corp.example/@corp%2fsecret";
    assert!(
        hook.authorize(secret, Some("@corp/secret"))
            .is_some(),
    );
    let recorded = footprint.lock().unwrap();
    assert!(recorded.allows(&context, &user("alice")));
    assert!(!recorded.allows(&context, &user("bob")));
    let url = "https://npm.corp.example/@corp%2fsecret";
    assert_eq!(context.classify(&user("bob"), url, Some("@corp/secret")), RouteClass::Public);
}

#[test]
fn upstream_per_package_rules_gate_alias_selection() {
    use pnpr_policy::{
        PackageRule,
        PackageRules,
    };
    use pnpr_registry::{
        Ecosystem,
        PackagePattern,
    };

    let mut config = base_config();
    let mut upstream = upstream_with_access("https://npm.corp.example/", "$authenticated");
    // The registry admits every authenticated caller, but `@corp/secret`
    // is refined down to alice.
    upstream.rules = PackageRules::new(
        vec![PackageRule {
            pattern: PackagePattern::parse("@corp/secret", Ecosystem::Npm)
                .expect("test pattern parses"),
            access: Some(AccessList::from_tokens(["alice"])),
            publish: None,
            unpublish: None,
        }],
        Some(AccessList::from_tokens(["$authenticated"])),
    );
    config.routing.upstreams.insert("corp".to_string(), upstream);
    let context = RouteContext::from_config(&config);

    let url = "https://npm.corp.example/@corp%2fsecret";
    // Alice is admitted by the per-package rule: proxied with the credential.
    assert!(matches!(
        context.classify(&user("alice"), url, Some("@corp/secret")),
        RouteClass::Proxied { .. },
    ));
    // Bob holds registry-level access but the per-package rule denies him:
    // no credential is handed out, matching the serving endpoint's denial,
    // his anonymous fetch fails closed instead of warming a private cache.
    assert_eq!(context.classify(&user("bob"), url, Some("@corp/secret")), RouteClass::Public);
    // Other names on the registry stay proxied for bob.
    assert!(matches!(
        context
            .classify(&user("bob"), "https://npm.corp.example/@corp%2ftool", Some("@corp/tool"),),
        RouteClass::Proxied { .. },
    ));
}

#[test]
fn upstream_credential_is_bounded_by_its_packages_claim() {
    use pnpr_registry::{
        Ecosystem,
        PackagePattern,
        Registries,
        Registry,
    };

    let mut config = base_config();
    config.routing.upstreams.insert(
        "corp".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    let patterns =
        vec![PackagePattern::parse("@corp/*", Ecosystem::Npm).expect("test pattern parses")];
    config.routing.registries = Registries::new(
        std::iter::once(("corp".to_string(), Registry::Upstream { patterns })).collect(),
        None,
    );
    let context = RouteContext::from_config(&config);

    let proxied =
        RouteClass::Proxied { alias: "corp".to_string(), credential_digest: corp_credential() };
    assert_eq!(
        context.classify(
            &user("alice"),
            "https://npm.corp.example/@corp%2ftool",
            Some("@corp/tool")
        ),
        proxied,
    );
    assert_eq!(
        context.classify(&user("alice"), "https://npm.corp.example/lodash", Some("lodash")),
        RouteClass::Public,
    );
    let descriptor = |package: &str| PrivateAccessDescriptor::Alias {
        alias: "corp".to_string(),
        credential_digest: corp_credential(),
        package: Some(package.to_string()),
    };
    assert!(context.allows_descriptor(&user("alice"), &descriptor("@corp/tool")));
    assert!(!context.allows_descriptor(&user("alice"), &descriptor("lodash")));
    let endpoint = format!("{}/npm/~corp/lodash", config.http.public_url());
    assert_eq!(context.classify(&user("alice"), &endpoint, Some("lodash")), RouteClass::Public);
}

#[test]
fn a_resolution_through_an_alias_an_earlier_one_skips_replays() {
    use pnpr_registry::{
        Ecosystem,
        PackagePattern,
        Registries,
        Registry,
    };

    let mut config = base_config();
    for name in ["scoped", "fallback"] {
        config.routing.upstreams.insert(
            name.to_string(),
            upstream_with_access("https://npm.corp.example/", "$authenticated"),
        );
    }
    let patterns =
        vec![PackagePattern::parse("@corp/*", Ecosystem::Npm).expect("test pattern parses")];
    config.routing.registries = Registries::new(
        std::iter::once(("scoped".to_string(), Registry::Upstream { patterns })).collect(),
        None,
    );
    let context = Arc::new(RouteContext::from_config(&config));
    let footprint = Arc::new(Mutex::new(Footprint::default()));
    let hook = RouteHook::new(
        Arc::clone(&context),
        user("alice"),
        Arc::clone(&footprint),
        Arc::from(b"secret".as_slice()),
    );

    assert!(
        hook.authorize("https://npm.corp.example/lodash", Some("lodash"))
            .is_some(),
    );
    assert!(
        footprint
            .lock()
            .unwrap()
            .allows(&context, &user("alice")),
    );
}

#[test]
fn upstream_with_access_is_a_proxied_route_matched_by_origin() {
    let mut config = base_config();
    config.routing.upstreams.insert(
        "corp".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    let context = RouteContext::from_config(&config);

    // An authorized caller selects the upstream as a proxied route.
    assert_eq!(
        context.classify(
            &user("alice"),
            "https://npm.corp.example/@acme%2fwidget",
            Some("@acme/widget")
        ),
        RouteClass::Proxied { alias: "corp".to_string(), credential_digest: corp_credential() },
    );
    // Routing is by registry origin, not a package glob, so any package on
    // that origin matches the same upstream.
    assert_eq!(
        context.classify(&user("alice"), "https://npm.corp.example/lodash", Some("lodash")),
        RouteClass::Proxied { alias: "corp".to_string(), credential_digest: corp_credential() },
    );
    // An unauthorized caller cannot select it: it gets no managed credential
    // (an anonymous public fetch), which the upstream rejects if the package
    // is private.
    assert_eq!(
        context.classify(&anon(), "https://npm.corp.example/lodash", Some("lodash")),
        RouteClass::Public,
    );
}

#[test]
fn upstream_credential_is_not_attached_over_a_mismatched_scheme() {
    let mut config = base_config();
    config.routing.upstreams.insert(
        "corp".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    let context = RouteContext::from_config(&config);

    // An https fetch matches the https upstream and gets the managed credential.
    assert_eq!(
        context.classify(&user("alice"), "https://npm.corp.example/lodash", Some("lodash")),
        RouteClass::Proxied { alias: "corp".to_string(), credential_digest: corp_credential() },
    );
    // A plain-http fetch to the same origin must NOT receive the https upstream's
    // server-owned token (nerf-darting strips the scheme); it falls through to
    // an anonymous public fetch instead.
    assert_eq!(
        context.classify(&user("alice"), "http://npm.corp.example/lodash", Some("lodash")),
        RouteClass::Public,
    );
}

#[test]
fn self_upstream_endpoint_url_classifies_as_proxied_for_authorized_caller() {
    let mut config = base_config();
    config.routing.upstreams.insert(
        "corp".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    let context = RouteContext::from_config(&config);
    // A request to pnpr's own `/npm/~corp/` endpoint resolves through the
    // corp upstream, using its current credential (the URL carries none).
    let url = format!("{}/npm/~corp/@acme%2fwidget", config.http.public_url());
    assert_eq!(
        context.classify(&user("alice"), &url, Some("@acme/widget")),
        RouteClass::Proxied { alias: "corp".to_string(), credential_digest: corp_credential() },
    );
    // An unauthorized caller gets no managed credential: a `/~<name>/` URL
    // is an upstream endpoint, never a hosted package, so it does not fall
    // through to the hosted-package policy; the anonymous fetch the endpoint
    // itself rejects is the fail-closed point.
    assert_eq!(context.classify(&anon(), &url, Some("@acme/widget")), RouteClass::Public);
    // An unknown upstream name is treated the same way.
    let ghost = format!("{}/npm/~ghost/@acme%2fwidget", config.http.public_url());
    assert_eq!(context.classify(&user("alice"), &ghost, Some("@acme/widget")), RouteClass::Public);
}

#[test]
fn self_endpoint_recognized_when_pnpr_is_served_under_a_path_prefix() {
    let mut config = base_config();
    // pnpr deployed behind a reverse proxy under a `/pnpr/` sub-path.
    config.http.public_url = Some("https://host.example/pnpr/".to_string());
    config.routing.upstreams.insert(
        "corp".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    let context = RouteContext::from_config(&config);
    // The path-preserving hosted prefix still recognizes the `/pnpr/npm/~corp/`
    // endpoint instead of dropping the `/pnpr` path and misclassifying it.
    assert_eq!(
        context.classify(
            &user("alice"),
            "https://host.example/pnpr/npm/~corp/@acme%2fwidget",
            Some("@acme/widget"),
        ),
        RouteClass::Proxied { alias: "corp".to_string(), credential_digest: corp_credential() },
    );
}

#[test]
fn upstream_without_access_is_an_anonymous_route() {
    let mut config = base_config();
    let mut headers = HeaderMap::new();
    headers.insert(AUTHORIZATION, HeaderValue::from_static(UPSTREAM_TOKEN));
    // A plain proxy upstream that does not declare `access:` is never offered
    // as a resolver private-route credential, but its origin is still
    // allowlisted (a configured registry) and fetched anonymously.
    config.routing.upstreams.insert(
        "mirror".to_string(),
        UpstreamConfig::with_defaults("https://npm.corp.example/".to_string(), headers),
    );
    let context = RouteContext::from_config(&config);
    assert!(context.allows_registry("https://npm.corp.example/lodash"));
    assert_eq!(
        context.classify(&user("alice"), "https://npm.corp.example/lodash", Some("lodash")),
        RouteClass::Public,
    );
}

#[test]
fn proxied_alias_accepts_team_member_identity() {
    use pnpr_policy::{
        AccessList,
        AccessToken,
        Identity,
    };

    let mut config = base_config();
    let mut upstream = upstream_with_access("https://npm.corp.example/", "$authenticated");
    upstream.set_access(AccessList::new(vec![AccessToken::Team("platform".to_string())]));
    config.routing.upstreams.insert("corp".to_string(), upstream);
    let context = RouteContext::from_config(&config);
    let url = "https://npm.corp.example/@acme%2fwidget";

    let member = Identity::member("alice", vec!["platform".to_string()]);
    assert_eq!(
        context.classify(&member, url, Some("@acme/widget")),
        RouteClass::Proxied { alias: "corp".to_string(), credential_digest: corp_credential() },
    );
    // A caller outside the alias's team gets no managed credential.
    assert_eq!(context.classify(&user("bob"), url, Some("@acme/widget")), RouteClass::Public);
}

#[test]
fn hosted_route_follows_package_access_policy() {
    let mut config = base_config();
    config.http.public_url = Some("https://pnpr.example/".to_string());
    // `Config::proxy` carries the registry-mock rules on the `local` hosted
    // registry: `@private/*` requires auth, the rest of the fixture
    // namespace is open.
    let context = RouteContext::from_config(&config);

    // `@private/*` requires auth: private+gated for an authorized caller. An
    // anonymous caller gets no managed credential (the hosted-serving
    // endpoint re-checks the policy and rejects it), so it never matches the
    // private hosted entry.
    assert_eq!(
        context.classify(
            &user("alice"),
            "https://pnpr.example/@private%2fpkg",
            Some("@private/pkg")
        ),
        RouteClass::Hosted { policy_id: "local\0@private/pkg".to_string() },
    );
    assert_eq!(
        context.classify(&anon(), "https://pnpr.example/@private%2fpkg", Some("@private/pkg")),
        RouteClass::Public,
    );
    // A package the hosted policy opens to everyone is public.
    assert_eq!(
        context.classify(&anon(), "https://pnpr.example/lodash", Some("lodash")),
        RouteClass::Public,
    );
}

#[test]
fn hosted_route_follows_rules_replaced_after_the_context_was_built() {
    let mut config = base_config();
    config.http.public_url = Some("https://pnpr.example/".to_string());
    let context = RouteContext::from_config(&config);
    let url = "https://pnpr.example/@private%2fpkg";
    let alice_reads = || context.classify(&user("alice"), url, Some("@private/pkg"));
    assert!(matches!(alice_reads(), RouteClass::Hosted { .. }));

    let rules = &config.routing.hosted["local"].rules;
    let table = rules.snapshot();
    let only_bob = table
        .rules()
        .iter()
        .map(|rule| {
            let access = Some(AccessList::from_tokens(["bob"]));
            (rule.pattern.clone(), RuleOverride { access, ..RuleOverride::default() })
        })
        .collect();
    rules.replace(table.with_overrides(None, only_bob).unwrap());

    assert_eq!(alice_reads(), RouteClass::Public);
}

#[test]
fn overlapping_upstream_access_reuses_only_the_selected_alias() {
    let mut config = base_config();
    // Two upstreams serving the same origin; `primary` is declared first, so
    // `select_alias` picks it for a caller authorized for both.
    config.routing.upstreams.insert(
        "primary".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    config.routing.upstreams.insert(
        "secondary".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    let context = RouteContext::from_config(&config);

    let mut via_primary = Footprint::default();
    via_primary.add(PrivateAccessDescriptor::Alias {
        alias: "primary".to_string(),
        credential_digest: corp_credential(),
        package: None,
    });
    assert!(via_primary.allows(&context, &user("alice")));

    // A lockfile routed through `secondary` must NOT be replayed for alice,
    // even though she is authorized for it; she resolves through `primary`.
    let mut via_secondary = Footprint::default();
    via_secondary.add(PrivateAccessDescriptor::Alias {
        alias: "secondary".to_string(),
        credential_digest: corp_credential(),
        package: None,
    });
    assert!(!via_secondary.allows(&context, &user("alice")));
}

#[test]
fn footprint_digest_is_stable_and_namespaced() {
    let mut footprint = Footprint::default();
    assert!(footprint.is_public());
    assert_eq!(footprint.digest(b"secret"), None);

    footprint.add(PrivateAccessDescriptor::Alias {
        alias: "corp".to_string(),
        credential_digest: corp_credential(),
        package: None,
    });
    assert!(!footprint.is_public());
    let digest = footprint.digest(b"secret").expect("private footprint has a digest");

    // Rotating the alias's credential moves to a new namespace.
    let mut rotated = Footprint::default();
    rotated.add(PrivateAccessDescriptor::Alias {
        alias: "corp".to_string(),
        credential_digest: rotated_credential(),
        package: None,
    });
    assert_ne!(digest, rotated.digest(b"secret").unwrap());

    // A different server secret yields a different (non-correlatable) key.
    assert_ne!(digest, footprint.digest(b"other-secret").unwrap());

    // The digest is order-independent (BTreeSet union).
    let mut one_order = Footprint::default();
    one_order.add(PrivateAccessDescriptor::Alias {
        alias: "x".to_string(),
        credential_digest: corp_credential(),
        package: None,
    });
    one_order.add(PrivateAccessDescriptor::Hosted { policy_id: "@p/*".to_string() });
    let mut other_order = Footprint::default();
    other_order.add(PrivateAccessDescriptor::Hosted { policy_id: "@p/*".to_string() });
    other_order.add(PrivateAccessDescriptor::Alias {
        alias: "x".to_string(),
        credential_digest: corp_credential(),
        package: None,
    });
    assert_eq!(one_order.digest(b"k"), other_order.digest(b"k"));
}

#[test]
fn route_hook_records_routes_and_returns_alias_credential() {
    let mut config = base_config();
    config.routing.upstreams.insert(
        "corp".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    let footprint = std::sync::Arc::new(std::sync::Mutex::new(Footprint::default()));
    let hook = RouteHook::new(
        Arc::new(RouteContext::from_config(&config)),
        user("alice"),
        std::sync::Arc::clone(&footprint),
        std::sync::Arc::from(b"secret".as_slice()),
    );

    // Public fetch: no upstream credential, no private footprint entry.
    assert_eq!(hook.authorize("https://registry.npmjs.org/lodash", Some("lodash")), None);
    // Private proxied fetch: the upstream credential is returned and recorded.
    assert_eq!(
        hook.authorize("https://npm.corp.example/@acme%2fwidget", Some("@acme/widget")),
        Some("Bearer upstream-secret".to_string()),
    );

    assert_eq!(
        hook.authorize(
            &format!("{}/npm/~corp/@acme%2fwidget", config.http.public_url()),
            Some("@acme/widget")
        ),
        None,
    );

    let footprint = footprint.lock().unwrap();
    assert!(!footprint.is_public());
    assert!(footprint.digest(b"secret").is_some());
}

#[test]
fn custom_headers_alone_select_a_private_route() {
    let mut config = base_config();
    let mut upstream = upstream_with_access("https://mirror.example/", "$authenticated");
    upstream.headers.clear();
    upstream.headers.insert("x-api-key", HeaderValue::from_static("example-key"));
    config.routing.upstreams.insert("mirror".into(), upstream);
    let footprint = Arc::new(std::sync::Mutex::new(Footprint::default()));
    let hook = RouteHook::new(
        Arc::new(RouteContext::from_config(&config)),
        user("reader"),
        Arc::clone(&footprint),
        Arc::from(b"secret".as_slice()),
    );
    assert_eq!(
        hook.request_headers("https://mirror.example/pkg", Some("pkg"))["x-api-key"],
        "example-key",
    );
    assert!(!footprint.lock().unwrap().is_public());
    assert!(
        hook.request_headers("https://other.example/pkg", Some("pkg"))
            .is_empty(),
    );
}

#[test]
fn metadata_scope_maps_route_classes() {
    let mut config = base_config();
    config.routing.upstreams.insert(
        "corp".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    let footprint = std::sync::Arc::new(std::sync::Mutex::new(Footprint::default()));
    let hook = RouteHook::new(
        Arc::new(RouteContext::from_config(&config)),
        user("alice"),
        std::sync::Arc::clone(&footprint),
        std::sync::Arc::from(b"server-secret".as_slice()),
    );

    // Public route → the shared global mirror.
    assert_eq!(
        hook.metadata_scope("https://registry.npmjs.org/lodash", Some("lodash")),
        MetadataCacheScope::Public,
    );
    // Authorized proxied route → a descriptor-scoped private mirror.
    let widget =
        hook.metadata_scope("https://npm.corp.example/@acme%2fwidget", Some("@acme/widget"));
    let MetadataCacheScope::Private { descriptor_id } = widget else {
        panic!("proxied route should be private, got {widget:?}");
    };
    assert!(!descriptor_id.is_empty());
    // The id is the HMAC of the alias descriptor; it must be stable.
    assert_eq!(
        descriptor_id,
        PrivateAccessDescriptor::Alias {
            alias: "corp".to_string(),
            credential_digest: corp_credential(),
            package: None,
        }
        .digest_id(b"server-secret"),
    );
    // metadata_scope is read-only: classifying must not grow the footprint.
    assert!(footprint.lock().unwrap().is_public());
}

#[test]
fn authorized_alias_users_share_metadata_scope() {
    let mut config = base_config();
    config.routing.upstreams.insert(
        "corp".to_string(),
        upstream_with_access("https://npm.corp.example/", "$authenticated"),
    );
    let context = Arc::new(RouteContext::from_config(&config));
    let secret = Arc::from(b"server-secret".as_slice());
    let alice = RouteHook::new(
        Arc::clone(&context),
        user("alice"),
        Arc::new(Mutex::new(Footprint::default())),
        Arc::clone(&secret),
    );
    let bob = RouteHook::new(
        context,
        user("bob"),
        Arc::new(Mutex::new(Footprint::default())),
        Arc::clone(&secret),
    );
    let url = "https://npm.corp.example/@acme%2fwidget";

    let alice_scope = alice.metadata_scope(url, Some("@acme/widget"));
    let bob_scope = bob.metadata_scope(url, Some("@acme/widget"));
    assert_eq!(alice_scope, bob_scope);

    let MetadataCacheScope::Private { descriptor_id } = alice_scope else {
        panic!("authorized alias route should be private");
    };
    assert_eq!(
        descriptor_id,
        PrivateAccessDescriptor::Alias {
            alias: "corp".to_string(),
            credential_digest: corp_credential(),
            package: None,
        }
        .digest_id(b"server-secret"),
    );
}

#[test]
fn descriptor_digest_id_depends_on_secret() {
    let descriptor = PrivateAccessDescriptor::Alias {
        alias: "corp".to_string(),
        credential_digest: corp_credential(),
        package: None,
    };
    assert_ne!(descriptor.digest_id(b"secret-a"), descriptor.digest_id(b"secret-b"));
    // Generation rotation moves the namespace.
    let rotated = PrivateAccessDescriptor::Alias {
        alias: "corp".to_string(),
        credential_digest: rotated_credential(),
        package: None,
    };
    assert_ne!(descriptor.digest_id(b"secret-a"), rotated.digest_id(b"secret-a"));
    // A package-qualified descriptor (an explicitly refined name) keys its
    // own namespace, distinct from the registry-scoped one.
    let qualified = PrivateAccessDescriptor::Alias {
        alias: "corp".to_string(),
        credential_digest: corp_credential(),
        package: Some("@corp/secret".to_string()),
    };
    assert_ne!(descriptor.digest_id(b"secret-a"), qualified.digest_id(b"secret-a"));
}

#[test]
fn self_upstream_endpoint_uses_ecosystem_scoped_credentials() {
    let mut config = base_config();
    config.routing.upstreams.insert(
        "npm/internal".to_string(),
        upstream_with_access("https://npm.corp.example/", "alice"),
    );
    config.routing.upstreams.insert(
        "cargo/internal".to_string(),
        upstream_with_access("https://cargo.corp.example/", "bob"),
    );
    let context = RouteContext::from_config(&config);
    let url = format!("{}/npm/~internal/demo", config.http.public_url());
    assert_eq!(
        context.classify(&user("alice"), &url, Some("demo")),
        RouteClass::Proxied {
            alias: "npm/internal".to_string(),
            credential_digest: corp_credential()
        },
    );
    assert_eq!(context.classify(&user("bob"), &url, Some("demo")), RouteClass::Public);
    assert_eq!(context.classify(&anon(), &url, Some("demo")), RouteClass::Public);
}

fn bob_grant(name: &str, include: &[&str], actions: &[pnpr_policy::Action]) -> pnpr_policy::Grant {
    let spec = pnpr_policy::GrantSpec {
        name: name.to_string(),
        include: include
            .iter()
            .map(ToString::to_string)
            .collect(),
        exclude: Vec::new(),
        subjects: actions
            .iter()
            .map(|action| ("bob".to_string(), *action))
            .collect(),
    };
    pnpr_policy::Grant::compile(&spec, pnpr_registry::Ecosystem::Npm).expect("test grant compiles")
}

/// An upstream bob reads every package through, and has `@approved/*`
/// fetched from.
fn upstream_caching_approved() -> UpstreamConfig {
    use pnpr_policy::Action;

    let upstream = upstream_with_access("https://npm.corp.example/", "bob");
    upstream.rules.set_grants(vec![
        bob_grant("read-all", &[], &[Action::Read]),
        bob_grant("cache-approved", &["@approved/*"], &[Action::Cache]),
    ]);
    upstream
}

/// The footprint of `identity` requesting `package` at `url`, and whether an
/// upstream credential was attached.
fn requested(
    context: &Arc<RouteContext>,
    identity: Identity,
    (url, package): (&str, &str),
) -> (Footprint, bool) {
    let footprint = Arc::new(Mutex::new(Footprint::default()));
    let hook = RouteHook::new(
        Arc::clone(context),
        identity,
        Arc::clone(&footprint),
        Arc::from(b"secret".as_slice()),
    );
    let credentialed = hook
        .authorize(url, Some(package))
        .is_some();
    let recorded = footprint.lock().unwrap().clone();
    (recorded, credentialed)
}

#[test]
fn an_alias_lends_its_credential_only_for_packages_the_caller_may_have_fetched() {
    let mut config = base_config();
    config.routing.upstreams.insert("corp".to_string(), upstream_caching_approved());
    let context = Arc::new(RouteContext::from_config(&config));

    let approved = ("https://npm.corp.example/@approved%2fpkg", "@approved/pkg");
    let (footprint, credentialed) = requested(&context, user("bob"), approved);
    assert!(credentialed);
    assert!(footprint.allows(&context, &user("bob")));
    let frozen = ("https://npm.corp.example/@frozen%2fsecret", "@frozen/secret");
    assert!(!requested(&context, user("bob"), frozen).1);

    let descriptor = |package: Option<&str>| PrivateAccessDescriptor::Alias {
        alias: "corp".to_string(),
        credential_digest: corp_credential(),
        package: package.map(str::to_owned),
    };
    assert!(!context.allows_descriptor(&user("bob"), &descriptor(Some("@frozen/secret"))));
    assert!(!context.allows_descriptor(&user("bob"), &descriptor(None)));

    let registry = |package| context.upstream_registry(&user("bob"), "corp", Some(package));
    assert!(registry("@frozen/secret").is_some());
    let fetchable =
        |package| context.fetchable_upstream_registry(&user("bob"), "corp", Some(package));
    assert!(fetchable("@approved/pkg").is_some());
    assert_eq!(fetchable("@frozen/secret"), None);
}

#[test]
fn a_read_through_the_own_endpoint_is_private_and_replays_without_cache() {
    use pnpr_policy::Action;

    let mut config = base_config();
    config.routing.upstreams.insert("corp".to_string(), upstream_caching_approved());
    let context = Arc::new(RouteContext::from_config(&config));
    let url = format!("{}/npm/~corp/@frozen%2fsecret", config.http.public_url());
    let secret = (url.as_str(), "@frozen/secret");

    let (footprint, credentialed) = requested(&context, user("bob"), secret);
    assert!(!credentialed);
    assert!(!footprint.is_public());
    assert!(footprint.allows(&context, &user("bob")));
    assert!(!footprint.allows(&context, &user("carol")));

    let rules = &config.routing.upstreams["corp"].rules;
    rules.set_grants(vec![bob_grant("read-all", &[], &[Action::Read])]);
    let (footprint, _) = requested(&context, user("bob"), secret);
    assert!(!footprint.is_public(), "a caller with `cache` on nothing still reads private data");
    assert!(footprint.allows(&context, &user("bob")));
    assert!(!footprint.allows(&context, &user("carol")));

    // Recorded without a package, it cannot be checked once readers differ.
    rules.set_grants(vec![bob_grant("read-some", &["@approved/*"], &[Action::Read])]);
    assert!(!footprint.allows(&context, &user("bob")));
}

#[test]
fn a_resolution_through_an_alias_an_earlier_one_may_not_fetch_replays() {
    use pnpr_policy::Action;

    let mut config = base_config();
    config.routing.upstreams.insert("primary".to_string(), upstream_caching_approved());
    let secondary = upstream_with_access("https://npm.corp.example/", "bob");
    secondary.rules.set_grants(vec![bob_grant("all", &[], &[Action::Read, Action::Cache])]);
    config.routing.upstreams.insert("secondary".to_string(), secondary);
    let context = Arc::new(RouteContext::from_config(&config));

    let url = "https://npm.corp.example/@frozen%2fsecret";
    assert_eq!(
        context.classify(&user("bob"), url, Some("@frozen/secret")),
        RouteClass::Proxied {
            alias: "secondary".to_string(),
            credential_digest: corp_credential(),
        },
    );
    let (footprint, credentialed) = requested(&context, user("bob"), (url, "@frozen/secret"));
    assert!(credentialed);
    assert!(footprint.allows(&context, &user("bob")));
}
