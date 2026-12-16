use super::{
    LoginReturn,
    MetadataFreshness,
    OidcState,
    SessionUser,
    groups::granted_teams,
    rejected,
    token_payload,
    token_verifier,
    verify_workload,
    workload::{
        binding_matches,
        validate_times,
    },
};
use axum::{
    Json,
    Router,
    extract::{
        Form,
        State,
    },
    routing::{
        get,
        post,
    },
};
use base64::{
    Engine as _,
    engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL_SAFE_NO_PAD,
};
use jiff::Timestamp;
use openidconnect::core::CoreJsonWebKeySet;
use p256::ecdsa::{
    Signature,
    SigningKey,
    signature::Signer as _,
};
use pnpr_config::oidc::{
    OidcBinding,
    OidcGroups,
    OidcLogin,
    OidcProvider,
    OidcTeamGrant,
    OidcWorkload,
};
use serde_json::{
    Value,
    json,
};
use sha2::{
    Digest as _,
    Sha256,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
    },
    sync::{
        Arc,
        Mutex,
    },
    time::{
        Duration,
        Instant,
    },
};
use url::Url;

impl OidcState {
    /// The session of a sign-in, held here as the server holds one the
    /// session store accepted.
    fn issue_session(
        &self,
        user: SessionUser,
        token_expiration: i64,
        lifetime: Duration,
        returns_to: LoginReturn,
    ) -> super::Result<super::LoginSession> {
        let session = self.prepare_session(user, token_expiration, lifetime, returns_to)?;
        self.admit_session(session.record.clone(), 0);
        Ok(session)
    }
}

fn signing_key() -> SigningKey {
    SigningKey::from_bytes((&[42u8; 32]).into()).unwrap()
}

fn jwks(key: &SigningKey) -> Value {
    let point = key.verifying_key().to_sec1_point(false);
    json!({"keys": [{"kty": "EC", "crv": "P-256", "alg": "ES256", "use": "sig", "kid": "test",
        "x": BASE64_URL_SAFE_NO_PAD.encode(point.x().unwrap()),
        "y": BASE64_URL_SAFE_NO_PAD.encode(point.y().unwrap())}]})
}

fn sign(payload: &Value, key: &SigningKey) -> String {
    let header = BASE64_URL_SAFE_NO_PAD.encode(br#"{"alg":"ES256","kid":"test"}"#);
    let payload = BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload).unwrap());
    let message = format!("{header}.{payload}");
    let signature: Signature = key.sign(message.as_bytes());
    format!("{message}.{}", BASE64_URL_SAFE_NO_PAD.encode(signature.to_bytes()))
}

fn config(issuer: &str) -> OidcProvider {
    OidcProvider {
        name: "example".to_string(),
        issuer: issuer.to_string(),
        audience: "pnpr-ci".to_string(),
        login: None,
        workloads: vec![OidcWorkload {
            identity: OidcBinding {
                subject: "repo:org/repo:ref:refs/heads/main".to_string(),
                user_id: "ci".to_string(),
                claims: BTreeMap::from([("repository_id".to_string(), "123".to_string())]),
            },
            registry: "private".to_string(),
            packages: vec!["@org/pkg".to_string()],
        }],
    }
}

fn payload(issuer: &str) -> Value {
    let now = Timestamp::now().as_second();
    json!({"iss": issuer, "aud": "pnpr-ci", "sub": "repo:org/repo:ref:refs/heads/main",
        "repository_id": "123", "groups": ["platform-eng", "sales"],
        "iat": now, "nbf": now, "exp": now + 300})
}

fn metadata(issuer: &str) -> Value {
    json!({"issuer": issuer, "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"), "jwks_uri": format!("{issuer}/jwks"),
        "response_types_supported": ["code"], "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["ES256"],
        "token_endpoint_auth_methods_supported": ["client_secret_basic"]})
}

/// The keys GitHub Actions' discovery document publishes: no
/// `authorization_endpoint` or `token_endpoint`.
fn workload_only_metadata(issuer: &str) -> Value {
    json!({"issuer": issuer, "jwks_uri": format!("{issuer}/jwks"),
        "response_types_supported": ["id_token"], "subject_types_supported": ["public", "pairwise"],
        "id_token_signing_alg_values_supported": ["RS256"], "scopes_supported": ["openid"],
        "claims_supported": ["sub", "aud", "exp", "iat", "iss", "repository_id"]})
}

#[test]
fn verifies_signature_issuer_audience_and_times() {
    let issuer = "https://issuer.example";
    let config = config(issuer);
    let keys: CoreJsonWebKeySet = serde_json::from_value(jwks(&signing_key())).unwrap();
    verify_workload(
        &config,
        &token_verifier(&config, &keys).unwrap(),
        &sign(&payload(issuer), &signing_key()),
    )
    .unwrap();
    for (claim, value) in [
        ("iss", json!("https://attacker.example")),
        ("aud", json!("other")),
        ("exp", json!(0)),
        ("nbf", json!(Timestamp::now().as_second() + 100)),
        ("iat", json!(Timestamp::now().as_second() + 100)),
        ("nbf", json!("tomorrow")),
        ("azp", json!("another-client")),
    ] {
        let mut claims = payload(issuer);
        claims[claim] = value;
        assert!(
            verify_workload(
                &config,
                &token_verifier(&config, &keys).unwrap(),
                &sign(&claims, &signing_key())
            )
            .is_err(),
            "accepted {claim}: {claims}",
        );
    }
    let other_key = SigningKey::from_bytes((&[43u8; 32]).into()).unwrap();
    assert!(
        verify_workload(
            &config,
            &token_verifier(&config, &keys).unwrap(),
            &sign(&payload(issuer), &other_key)
        )
        .is_err()
    );
    let unsigned = format!(
        "{}.{}.",
        BASE64_URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#),
        BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload(issuer)).unwrap()),
    );
    assert!(verify_workload(&config, &token_verifier(&config, &keys).unwrap(), &unsigned).is_err());
    for missing in ["iss", "aud", "sub", "exp", "iat"] {
        let mut claims = payload(issuer);
        claims
            .as_object_mut()
            .unwrap()
            .remove(missing);
        assert!(
            verify_workload(
                &config,
                &token_verifier(&config, &keys).unwrap(),
                &sign(&claims, &signing_key())
            )
            .is_err(),
            "accepted missing {missing}",
        );
    }
}

#[test]
fn bindings_require_exact_subject_and_string_claims() {
    let config = config("https://issuer.example");
    let binding = &config.workloads[0].identity;
    let mut claims = payload(&config.issuer);
    assert!(binding_matches(binding, &claims));
    claims["sub"] = json!("repo:org/repo:pull_request");
    assert!(!binding_matches(binding, &claims));
    claims["sub"] = json!(binding.subject);
    for value in [json!(123), json!("124"), Value::Null, json!(["123"])] {
        claims["repository_id"] = value;
        assert!(!binding_matches(binding, &claims), "accepted {claims}");
    }
}

struct MockProvider {
    issuer: String,
    key: SigningKey,
    nonce: Mutex<Option<String>>,
    challenge: Mutex<Option<String>>,
    key_requests: Mutex<usize>,
    token_requests: Mutex<usize>,
    advertised: Advertised,
    discovery: DiscoveryGate,
}
/// What the mock's discovery document and key set advertise.
struct Advertised {
    auth_method: Mutex<String>,
    workload_only: std::sync::atomic::AtomicBool,
    rotated_key: Mutex<Option<SigningKey>>,
}
#[derive(Default)]
struct DiscoveryGate {
    delay_discovery: std::sync::atomic::AtomicBool,
    discovery_started: tokio::sync::Notify,
    release_discovery: tokio::sync::Notify,
}

async fn mock_provider() -> (Arc<MockProvider>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let state = Arc::new(MockProvider {
        issuer: format!("http://{}", listener.local_addr().unwrap()),
        key: signing_key(),
        nonce: Mutex::new(None),
        challenge: Mutex::new(None),
        key_requests: Mutex::new(0),
        token_requests: Mutex::new(0),
        advertised: Advertised {
            auth_method: Mutex::new("client_secret_basic".to_string()),
            workload_only: std::sync::atomic::AtomicBool::new(false),
            rotated_key: Mutex::new(None),
        },
        discovery: DiscoveryGate::default(),
    });
    let router = Router::new()
        .route("/.well-known/openid-configuration", get(async |State(state): State<Arc<MockProvider>>| {
                state.discovery.wait().await;
                if state.advertised.workload_only.load(std::sync::atomic::Ordering::Relaxed) {
                    return Json(workload_only_metadata(&state.issuer));
                }
                let mut document = metadata(&state.issuer);
                document["token_endpoint_auth_methods_supported"] = json!([*state.advertised.auth_method.lock().unwrap()]);
                Json(document)
            }))
        .route("/other-tenant/.well-known/openid-configuration", get(async |State(state): State<Arc<MockProvider>>| {
            Json(metadata(&state.issuer))
        }))
        .route("/jwks", get(async |State(state): State<Arc<MockProvider>>| {
            *state.key_requests.lock().unwrap() += 1;
            Json(jwks(state.advertised.rotated_key.lock().unwrap().as_ref().unwrap_or(&state.key)))
        }))
        .route("/token", post(async |State(state): State<Arc<MockProvider>>, Form(form): Form<HashMap<String, String>>| {
            *state.token_requests.lock().unwrap() += 1;
            if form.get("code").is_some_and(|code| code == "invalid") {
                return Json(json!({"error": "invalid_grant"}));
            }
            assert_eq!(form.get("grant_type").unwrap(), "authorization_code");
                if *state.advertised.auth_method.lock().unwrap() == "client_secret_post" {
                    assert_eq!(form.get("client_secret").unwrap(), "secret");
                    assert_eq!(form.get("client_id").unwrap(), "pnpr-ci");
                }
            let challenge = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(form.get("code_verifier").unwrap().as_bytes()));
            assert_eq!(Some(challenge), *state.challenge.lock().unwrap());
            let mut claims = payload(&state.issuer);
            claims["nonce"] = json!(*state.nonce.lock().unwrap());
            Json(json!({"access_token": "access", "token_type": "Bearer", "id_token": sign(&claims, &state.key)}))
        })).with_state(Arc::clone(&state));
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (state, task)
}

#[tokio::test]
async fn discovers_caches_and_enforces_workload_bindings() {
    let (provider, task) = mock_provider().await;
    let state = OidcState::new(&[config(&provider.issuer)], "https://registry.example").unwrap();
    let token = sign(&payload(&provider.issuer), &provider.key);
    for _ in 0..2 {
        assert_eq!(
            state
                .workload(&token)
                .await
                .unwrap()
                .unwrap()
                .workload
                .identity
                .user_id,
            "ci",
        );
    }
    assert_eq!(*provider.key_requests.lock().unwrap(), 1);
    let mut claims = payload(&provider.issuer);
    claims["repository_id"] = json!("456");
    assert!(
        state
            .workload(&sign(&claims, &provider.key))
            .await
            .is_err(),
    );
    claims["iss"] = json!("http://127.0.0.1:1");
    assert!(
        state
            .workload(&sign(&claims, &provider.key))
            .await
            .is_err(),
    );
    assert_eq!(*provider.key_requests.lock().unwrap(), 1);
    assert!(
        state
            .workload("ordinary-pnpr-token")
            .await
            .unwrap()
            .is_none(),
    );
    task.abort();
}

#[test]
fn revoking_a_user_drops_only_that_users_sessions() {
    let state = OidcState::new(&[], "http://localhost").unwrap();
    let user =
        |name: &str| SessionUser { user_id: name.to_string(), teams: Vec::new(), binding: None };
    let expires = Timestamp::now().as_second() + 60;
    let alice = state
        .issue_session(
            user("alice"),
            expires,
            OidcLogin::DEFAULT_SESSION_LIFETIME,
            LoginReturn::Token,
        )
        .unwrap();
    let alice_again = state
        .issue_session(
            user("alice"),
            expires,
            OidcLogin::DEFAULT_SESSION_LIFETIME,
            LoginReturn::Token,
        )
        .unwrap();
    let bob = state
        .issue_session(
            user("bob"),
            expires,
            OidcLogin::DEFAULT_SESSION_LIFETIME,
            LoginReturn::Token,
        )
        .unwrap();

    assert_eq!(state.revoke_user_sessions("alice"), 2);
    assert!(state.session(&alice.token).is_err());
    assert!(state.session(&alice_again.token).is_err());
    assert_eq!(
        state
            .session(&bob.token)
            .unwrap()
            .unwrap()
            .user_id,
        "bob",
    );
}

#[test]
fn sessions_expire_and_configuration_fails_closed() {
    let state = OidcState::new(&[], "http://localhost").unwrap();
    let alice = || SessionUser { user_id: "alice".to_string(), teams: Vec::new(), binding: None };
    assert!(
        state
            .issue_session(alice(), 0, OidcLogin::DEFAULT_SESSION_LIFETIME, LoginReturn::Token)
            .is_err(),
    );
    let session = state
        .issue_session(
            alice(),
            Timestamp::now().as_second() + 60,
            OidcLogin::DEFAULT_SESSION_LIFETIME,
            LoginReturn::Token,
        )
        .unwrap();
    state.browser.sessions
        .lock()
        .unwrap()
        .live_mut()
        .for_each(|session| session.expires = 0);
    assert!(state.session(&session.token).is_err());
    let mut config = config("https://issuer.example");
    config.name = "../bad".to_string();
    assert!(OidcState::new(&[config], "https://registry.example").is_err());
    assert!(token_payload(&"a".repeat(20_000)).is_err());
    assert!(validate_times(&json!({"iat": 1, "exp": 0})).is_err());
}

#[tokio::test]
async fn workloads_verify_against_issuers_without_an_authorization_endpoint() {
    let (provider, task) = mock_provider().await;
    provider.advertised.workload_only.store(true, std::sync::atomic::Ordering::Relaxed);
    let state = OidcState::new(&[config(&provider.issuer)], "https://registry.example").unwrap();
    let token = sign(&payload(&provider.issuer), &provider.key);
    let workload = state
        .workload(&token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(workload.workload.identity.user_id, "ci");
    let mut login = config(&provider.issuer);
    login.login = Some(OidcLogin {
        scim: false,
        client_secret: None,
        users: vec![login.workloads.remove(0).identity],
        groups: None,
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    let state = OidcState::new(&[login], "https://registry.example").unwrap();
    assert!(state.start("example", LoginReturn::Token).await.is_err());
    task.abort();
}

#[tokio::test]
async fn discovery_requires_a_document_for_the_configured_issuer() {
    let (provider, task) = mock_provider().await;
    for issuer in
        [format!("{}/missing", provider.issuer), format!("{}/other-tenant", provider.issuer)]
    {
        let state = OidcState::new(&[config(&issuer)], "https://registry.example").unwrap();
        assert!(
            state
                .workload(&sign(&payload(&issuer), &provider.key))
                .await
                .is_err(),
            "{issuer}",
        );
    }
    assert_eq!(*provider.key_requests.lock().unwrap(), 0);
    task.abort();
}

#[tokio::test]
async fn workloads_verify_after_the_signing_key_rotates() {
    let (provider, task) = mock_provider().await;
    let state = OidcState::new(&[config(&provider.issuer)], "https://registry.example").unwrap();
    state
        .workload(&sign(&payload(&provider.issuer), &provider.key))
        .await
        .unwrap();
    let rotated = SigningKey::from_bytes((&[43u8; 32]).into()).unwrap();
    let token = sign(&payload(&provider.issuer), &rotated);
    *provider.advertised.rotated_key.lock().unwrap() = Some(rotated);
    state.providers["example"].metadata.lock().await.attempted_at =
        Instant::now().checked_sub(Duration::from_secs(31));
    let workload = state
        .workload(&token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(workload.workload.identity.user_id, "ci");
    assert_eq!(*provider.key_requests.lock().unwrap(), 2);
    task.abort();
}

#[tokio::test]
async fn refresh_is_bounded_and_recovers_after_expiration() {
    let (provider, task) = mock_provider().await;
    let state = OidcState::new(&[config(&provider.issuer)], "https://registry.example").unwrap();
    let configured = state.providers.get("example").unwrap();
    state.metadata(configured, MetadataFreshness::Cached).await.unwrap();
    for _ in 0..3 {
        state.metadata(configured, MetadataFreshness::Refetched).await.unwrap();
    }
    assert_eq!(*provider.key_requests.lock().unwrap(), 1);
    configured.metadata.lock().await.attempted_at = Some(
        Instant::now()
            .checked_sub(Duration::from_secs(31))
            .unwrap(),
    );
    state.metadata(configured, MetadataFreshness::Refetched).await.unwrap();
    assert_eq!(*provider.key_requests.lock().unwrap(), 2);
    task.abort();
}

#[test]
fn verifies_rs256_workload_tokens() {
    use openidconnect::{
        PrivateSigningKey as _,
        core::{
            CoreJwsSigningAlgorithm,
            CoreRsaPrivateSigningKey,
        },
    };
    let key = CoreRsaPrivateSigningKey::from_pem(
        include_str!("../../tests/fixtures/oidc-test-key.pem"),
        None,
    )
    .unwrap();
    let issuer = "https://token.actions.githubusercontent.com";
    let keys = CoreJsonWebKeySet::new(vec![key.as_verification_key()]);
    let header = BASE64_URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256"}"#);
    let payload = BASE64_URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload(issuer)).unwrap());
    let message = format!("{header}.{payload}");
    let signature =
        key.sign(&CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256, message.as_bytes()).unwrap();
    let token = format!("{message}.{}", BASE64_URL_SAFE_NO_PAD.encode(signature));
    verify_workload(&config(issuer), &token_verifier(&config(issuer), &keys).unwrap(), &token)
        .unwrap();
}

#[tokio::test]
async fn rejects_expired_state_and_wrong_nonce() {
    let (provider, task) = mock_provider().await;
    let mut config = config(&provider.issuer);
    config.login = Some(OidcLogin {
        scim: false,
        client_secret: None,
        users: vec![config.workloads.remove(0).identity],
        groups: None,
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    let state = OidcState::new(&[config], "https://registry.example").unwrap();
    let start = state.start("example", LoginReturn::Token).await.unwrap();
    let query: HashMap<_, _> = Url::parse(&start.url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    *provider.nonce.lock().unwrap() = Some("wrong-nonce".to_string());
    *provider.challenge.lock().unwrap() = Some(query["code_challenge"].clone());
    assert!(
        state
            .finish("example", &start.state, &start.browser_secret, "code", |_| Err::<String, _>(
                rejected()
            ))
            .await
            .is_err(),
    );
    let held = state.browser.sessions
        .lock()
        .unwrap()
        .len();
    assert_eq!(held, 0);
    let start = state.start("example", LoginReturn::Token).await.unwrap();
    let mut login = state.open_login(&start.browser_secret).unwrap();
    login.expires = Timestamp::now().as_second() - 1;
    let expired_cookie = state.seal_login(&login).unwrap();
    assert!(
        state
            .finish("example", &start.state, &expired_cookie, "code", |_| Err::<String, _>(
                rejected()
            ))
            .await
            .is_err(),
    );
    task.abort();
}

#[tokio::test]
async fn selects_client_secret_post_from_discovery() {
    let (provider, task) = mock_provider().await;
    let mut config = config(&provider.issuer);
    config.login = Some(OidcLogin {
        scim: false,
        client_secret: Some("secret".to_string().into()),
        users: vec![config.workloads.remove(0).identity],
        groups: None,
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    let state = OidcState::new(&[config], "https://registry.example").unwrap();
    *provider.advertised.auth_method.lock().unwrap() = "client_secret_post".to_string();
    let start = state.start("example", LoginReturn::Token).await.unwrap();
    let query: HashMap<_, _> = Url::parse(&start.url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    *provider.nonce.lock().unwrap() = Some(query["nonce"].clone());
    *provider.challenge.lock().unwrap() = Some(query["code_challenge"].clone());
    state
        .finish("example", &start.state, &start.browser_secret, "code", |_| {
            Err::<String, _>(rejected())
        })
        .await
        .unwrap();
    task.abort();
}

#[tokio::test]
async fn anonymous_login_starts_cannot_exhaust_or_evict_active_flows() {
    let (provider, task) = mock_provider().await;
    let mut config = config(&provider.issuer);
    config.login = Some(OidcLogin {
        scim: false,
        client_secret: None,
        users: vec![config.workloads.remove(0).identity],
        groups: None,
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    let state = OidcState::new(&[config], "https://registry.example").unwrap();
    let start = state.start("example", LoginReturn::Token).await.unwrap();
    let query: HashMap<_, _> = Url::parse(&start.url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    *provider.nonce.lock().unwrap() = Some(query["nonce"].clone());
    *provider.challenge.lock().unwrap() = Some(query["code_challenge"].clone());
    for _ in 0..super::MAX_ENTRIES + 32 {
        state.start("example", LoginReturn::Token).await.unwrap();
    }
    assert!(
        state.consumed
            .lock()
            .unwrap()
            .is_empty(),
    );
    state
        .finish("example", &start.state, &start.browser_secret, "code", |_| {
            Err::<String, _>(rejected())
        })
        .await
        .unwrap();
    assert!(
        state
            .finish("example", &start.state, &start.browser_secret, "code", |_| Err::<String, _>(
                rejected()
            ))
            .await
            .is_err(),
    );
    task.abort();
}

#[tokio::test]
async fn valid_workloads_do_not_wait_for_a_forced_network_refresh() {
    let (provider, task) = mock_provider().await;
    let state =
        Arc::new(OidcState::new(&[config(&provider.issuer)], "https://registry.example").unwrap());
    let token = sign(&payload(&provider.issuer), &provider.key);
    state.workload(&token).await.unwrap();
    state.providers["example"].metadata.lock().await.attempted_at =
        Instant::now().checked_sub(Duration::from_secs(31));
    provider.discovery.delay_discovery.store(true, std::sync::atomic::Ordering::Relaxed);
    let refreshing = Arc::clone(&state);
    let refresh = tokio::spawn(async move {
        refreshing.metadata(&refreshing.providers["example"], MetadataFreshness::Refetched).await
    });
    tokio::time::timeout(Duration::from_secs(2), provider.discovery.discovery_started.notified())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_millis(100), state.workload(&token))
        .await
        .unwrap()
        .unwrap();
    provider.discovery.release_discovery.notify_one();
    refresh.await.unwrap().unwrap();
    task.abort();
}

#[tokio::test]
async fn failed_callbacks_are_rejected_on_repeated_and_concurrent_attempts() {
    let (provider, task) = mock_provider().await;
    let mut config = config(&provider.issuer);
    config.login = Some(OidcLogin {
        scim: false,
        client_secret: None,
        users: vec![config.workloads.remove(0).identity],
        groups: None,
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    let state = OidcState::new(&[config], "https://registry.example").unwrap();
    let start = state.start("example", LoginReturn::Token).await.unwrap();
    let first = state.finish("example", &start.state, &start.browser_secret, "invalid", |_| {
        Err::<String, _>(rejected())
    });
    let concurrent =
        state.finish("example", &start.state, &start.browser_secret, "invalid", |_| {
            Err::<String, _>(rejected())
        });
    let (first, concurrent) = tokio::join!(first, concurrent);
    assert!(first.is_err());
    assert!(concurrent.is_err());
    assert!(
        state
            .finish(
                "example",
                &start.state,
                &start.browser_secret,
                "invalid",
                |_| Err::<String, _>(rejected())
            )
            .await
            .is_err(),
    );
    assert_eq!(*provider.token_requests.lock().unwrap(), 1);
    let held = state.browser.sessions
        .lock()
        .unwrap()
        .len();
    assert_eq!(held, 0);
    task.abort();
}

#[tokio::test]
async fn callback_capacity_recovers_without_blocking_unattempted_logins() {
    let (provider, task) = mock_provider().await;
    let mut config = config(&provider.issuer);
    config.login = Some(OidcLogin {
        scim: false,
        client_secret: None,
        users: vec![config.workloads.remove(0).identity],
        groups: None,
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    let state = OidcState::new(&[config], "https://registry.example").unwrap();
    let start = state.start("example", LoginReturn::Token).await.unwrap();
    for index in 0..super::MAX_ENTRIES + 32 {
        state
            .record_attempt(&index.to_string())
            .unwrap();
    }
    assert_eq!(state.attempts.lock().unwrap().len(), super::MAX_ENTRIES);
    let permits = state.exchanges.try_acquire_many(16).unwrap();
    assert!(
        state
            .finish(
                "example",
                &start.state,
                &start.browser_secret,
                "invalid",
                |_| Err::<String, _>(rejected())
            )
            .await
            .is_err(),
    );
    assert_eq!(*provider.token_requests.lock().unwrap(), 0);
    drop(permits);
    let query: HashMap<_, _> = Url::parse(&start.url)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    *provider.nonce.lock().unwrap() = Some(query["nonce"].clone());
    *provider.challenge.lock().unwrap() = Some(query["code_challenge"].clone());
    state
        .finish("example", &start.state, &start.browser_secret, "code", |_| {
            Err::<String, _>(rejected())
        })
        .await
        .unwrap();
    assert_eq!(*provider.token_requests.lock().unwrap(), 1);
    task.abort();
}

impl DiscoveryGate {
    async fn wait(&self) {
        if self.delay_discovery.load(std::sync::atomic::Ordering::Relaxed) {
            self.discovery_started.notify_one();
            self.release_discovery.notified().await;
        }
    }
}

/// Groups config granting `team` for each `(group, team)`.
fn groups(grants: &[(&str, &str)]) -> OidcGroups {
    let teams = grants
        .iter()
        .map(|(group, team)| OidcTeamGrant {
            group: (*group).to_string(),
            team_id: (*team).to_string(),
        })
        .collect();
    OidcGroups { claim: "groups".to_string(), teams }
}

#[test]
fn a_groups_claim_grants_the_teams_of_the_groups_it_lists() {
    let login = OidcLogin {
        scim: false,
        client_secret: None,
        users: Vec::new(),
        groups: Some(groups(&[("eng", "platform"), ("eng", "release"), ("ops", "ops")])),
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    };
    let teams = |payload: Value| -> Vec<String> {
        granted_teams(&login, &payload)
            .into_iter()
            .map(|grant| grant.team_id)
            .collect()
    };
    assert_eq!(teams(json!({"groups": ["eng"]})), ["platform", "release"]);
    assert_eq!(teams(json!({"groups": "ops"})), ["ops"]);
    assert!(teams(json!({"groups": [1, "eng"]})).is_empty());
    assert!(teams(json!({"groups": {"eng": true}})).is_empty());
    assert!(teams(json!({})).is_empty());
    let no_groups = OidcLogin { groups: None, ..login.clone() };
    assert!(granted_teams(&no_groups, &json!({"groups": ["eng"]})).is_empty());
}

#[test]
fn a_handoff_code_redeems_its_session_once() {
    let state = OidcState::new(&[], "https://registry.example").unwrap();
    let alice = SessionUser { user_id: "alice".to_string(), teams: Vec::new(), binding: None };
    let session = state
        .issue_session(
            alice,
            Timestamp::now().as_second() + 60,
            OidcLogin::DEFAULT_SESSION_LIFETIME,
            LoginReturn::Ui,
        )
        .unwrap();
    let token = session.token.clone();
    let code = state.hand_off(session).unwrap();

    assert!(state.redeem_handoff("unknown").is_err());
    let redeemed = state.redeem_handoff(&code).unwrap();
    assert_eq!(redeemed.token, token);
    assert_eq!(redeemed.returns_to, LoginReturn::Ui);
    assert!(state.redeem_handoff(&code).is_err());
}

#[test]
fn empty_client_secret_is_rejected() {
    let mut config = config("https://issuer.example");
    config.login = Some(OidcLogin {
        scim: false,
        client_secret: Some("   ".to_string().into()),
        users: vec![OidcBinding {
            subject: "user-1".to_string(),
            user_id: "alice".to_string(),
            claims: BTreeMap::new(),
        }],
        groups: None,
        session_lifetime: OidcLogin::DEFAULT_SESSION_LIFETIME,
    });
    let Err(err) = OidcState::new(&[config], "https://registry.example") else {
        panic!("expected invalid config error");
    };
    assert!(err.to_string().contains("client secret cannot be empty"), "{err}");
}

mod password_cleanup;

mod browser_login;

mod session_limits;
