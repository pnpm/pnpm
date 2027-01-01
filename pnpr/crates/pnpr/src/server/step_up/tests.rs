use super::needs_recent_sign_in;
use crate::server::{
    AppState,
    state_and_router,
};
use axum::{
    Router,
    body::Body,
    http::{
        Method,
        Request,
        StatusCode,
        header,
    },
    response::Response,
};
use pnpr_auth::{
    AuthState,
    oidc::{
        OidcState,
        SessionBinding,
        SessionRecord,
        SessionUser,
    },
};
use serde_json::Value;
use std::{
    net::SocketAddr,
    sync::atomic::{
        AtomicUsize,
        Ordering,
    },
};
use tower::ServiceExt as _;

mod oci_tokens;

const CONFIG: &str = "
registries:
  private:
    type: hosted
  crates:
    type: hosted
    ecosystem: cargo
    access: $authenticated
  images:
    type: hosted
    ecosystem: oci
    packages:
      'acme/*':
        access: $authenticated
        publish: $authenticated
oci:
  bearerAuth: true
auth:
  oidc:
    - name: company
      issuer: https://identity.example
      audience: client-id
      login:
        users:
          - subject: subject-1
            userId: ACCOUNT
";

const HOUR: i64 = 3600;
const TOKENS: &str = "/-/npm/v1/tokens";

struct Registry {
    state: AppState,
    router: Router,
    account: String,
    directory: tempfile::TempDir,
}

impl Registry {
    async fn start() -> Self {
        let auth = AuthState::in_memory();
        let account = auth.users.provision_user("alice").await.unwrap();
        let directory = tempfile::TempDir::new().unwrap();
        let path = directory.path().join("config.yaml");
        std::fs::write(&path, CONFIG.replace("ACCOUNT", &account)).unwrap();
        let config = pnpr_fixtures::load_seeded_config(
            &path,
            "127.0.0.1:0".parse::<SocketAddr>().unwrap(),
            Some("https://registry.example".to_string()),
        );
        let (state, router) = state_and_router(config, auth, None).unwrap();
        Registry { state, router, account, directory }
    }

    /// A session of `user_id`, stored and held as a sign-in's is. It expires
    /// in a day and writes for `write_window` more seconds, or only reads
    /// when that is `None`.
    async fn session(&self, user_id: &str, write_window: Option<i64>) -> String {
        static ISSUED: AtomicUsize = AtomicUsize::new(0);
        let token = format!("pnpr_oidc_test-{}", ISSUED.fetch_add(1, Ordering::Relaxed));
        let now = jiff::Timestamp::now().as_second();
        let binding = SessionBinding {
            provider: "company".to_string(),
            issuer: "https://identity.example".to_string(),
            subject: "subject-1".to_string(),
            through_scim: false,
        };
        let record = SessionRecord {
            key: OidcState::session_key(&token),
            user: SessionUser {
                user_id: user_id.to_string(),
                teams: Vec::new(),
                binding: Some(binding),
            },
            expires: now + 24 * HOUR,
            writes_until: now + write_window.unwrap_or(-1),
        };
        crate::server::session_store::admit_session(&self.state, record, None)
            .await
            .unwrap();
        token
    }

    async fn send(&self, request: axum::http::request::Builder, body: &'static str) -> Response {
        let request = request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap();
        self.router
            .clone()
            .oneshot(request)
            .await
            .unwrap()
    }

    /// Ask for a token as the holder of `session` with `proof` of a newer
    /// sign-in. Returns the response and the renewal's audit record.
    async fn renew(&self, session: &str, proof: &str) -> (Response, String) {
        let log = self.directory.path().join("audit.log");
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(std::fs::File::create(&log).unwrap())
            .finish();
        let response = {
            let _default = tracing::subscriber::set_default(subscriber);
            self.create_token(session, Some(proof), "{}").await
        };
        let audit = std::fs::read_to_string(&log).unwrap();
        let renewal = audit
            .lines()
            .find(|line| line.contains("auth.session_renew"))
            .unwrap_or_else(|| panic!("no renewal record in {audit}"));
        (response, renewal.to_string())
    }

    /// Ask for a token as the holder of `session`, proving a newer sign-in
    /// with `proof`.
    async fn create_token(
        &self,
        session: &str,
        proof: Option<&str>,
        body: &'static str,
    ) -> Response {
        let mut request = Request::post(TOKENS).header(header::AUTHORIZATION, bearer(session));
        if let Some(proof) = proof {
            request = request.header("npm-otp", proof);
        }
        self.send(request, body).await
    }
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

async fn json(response: Response) -> Value {
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice(&body).unwrap()
}

fn is_challenge(response: &Response) -> bool {
    response.status() == StatusCode::UNAUTHORIZED
        && response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .is_some_and(|challenge| challenge == "otp")
}

#[test]
fn signing_in_and_out_and_staging_need_no_recent_sign_in() {
    let exempt = [
        (Method::POST, "/-/v1/login"),
        (Method::POST, "/~private/-/v1/login"),
        (Method::POST, "/npm/~private/-/v1/login"),
        (Method::PUT, "/-/user/org.couchdb.user:alice"),
        (Method::PUT, "/npm/-/user/org.couchdb.user:alice"),
        (Method::DELETE, "/-/user/token/pnpr_oidc_token"),
        (Method::DELETE, "/~private/-/user/token/pnpr_oidc_token"),
        (Method::DELETE, "/npm/-/user/token/pnpr_oidc_token"),
        (Method::DELETE, "/npm/~private/-/user/token/pnpr_oidc_token"),
        (Method::PUT, "/-/pnpr/v0/publish/archives/sha512-abc"),
        (Method::PUT, "/npm/-/pnpr/v0/publish/archives/sha512-abc"),
        (Method::PUT, "/npm/~private/-/pnpr/v0/publish/archives/sha512-abc"),
        (Method::GET, "/npm/pkg"),
        (Method::POST, "/-/pnpr/v0/resolve"),
    ];
    for (method, path) in exempt {
        assert!(!needs_recent_sign_in(&method, path), "{method} {path}");
    }
}

#[test]
fn every_other_write_needs_a_recent_sign_in() {
    let guarded = [
        (Method::PUT, "/npm/pkg"),
        (Method::PUT, "/-/pnpr/v0/publish"),
        (Method::POST, "/-/npm/v1/tokens"),
        (Method::POST, "/npm/~private/-/npm/v1/tokens"),
        (Method::DELETE, "/-/npm/v1/tokens/token/key"),
        (Method::DELETE, "/npm/pkg/-rev/1"),
        (Method::POST, "/-/npm/v1/user"),
    ];
    for (method, path) in guarded {
        assert!(needs_recent_sign_in(&method, path), "{method} {path}");
    }
}

/// A path that only resembles an exempt route could reach a route that takes
/// a path parameter, such as a package's.
#[test]
fn a_path_that_resembles_an_exempt_route_needs_a_recent_sign_in() {
    let lookalikes = [
        (Method::PUT, "/-/pnpr/v0/publish/archives/"),
        (Method::DELETE, "/-/pnpr/v0/publish/archives/sha512-abc"),
        (Method::PUT, "/-/pnpr/v0/publish/archives/sha512-abc/more"),
        (Method::PUT, "/-/pnpr/v0/compiler-cache/cache/-/pnpr/v0/publish/archives/key"),
        (Method::PUT, "/npm/pkg/-/user/token"),
        (Method::PUT, "/npm/-/user"),
        (Method::PUT, "/npm/-/user/name/-rev/1"),
        (Method::DELETE, "/npm/-/user/-/file.tgz/-rev/1"),
        (Method::DELETE, "/-/user/alice"),
        (Method::DELETE, "/-/user/token/a/b"),
        (Method::PUT, "/-/user/token/pnpr_oidc_token"),
        (Method::PUT, "/-/v1/login"),
        (Method::POST, "/-/v1/login/extra"),
        (Method::POST, "/npmx/-/v1/login"),
    ];
    for (method, path) in lookalikes {
        assert!(needs_recent_sign_in(&method, path), "{method} {path}");
    }
}

#[tokio::test]
async fn a_session_past_its_write_window_reads_and_is_challenged_on_a_write() {
    let registry = Registry::start().await;
    let session = registry.session(&registry.account, None).await;

    let whoami = Request::get("/-/whoami").header(header::AUTHORIZATION, bearer(&session));
    let whoami = registry.send(whoami, "").await;
    assert_eq!(whoami.status(), StatusCode::OK);
    assert_eq!(json(whoami).await["username"], "alice");

    let refused = registry.create_token(&session, None, "{}").await;
    assert!(is_challenge(&refused), "{}", refused.status());
    let notice = refused.headers()["npm-notice"]
        .to_str()
        .unwrap()
        .to_string();
    assert!(notice.starts_with("Enter the code "), "{notice}");
    let challenge = json(refused).await;
    assert_eq!(challenge["authUrl"], "https://registry.example/-/v1/login/device");
    let done_url = challenge["doneUrl"].as_str().unwrap();
    let poll = done_url.strip_prefix("https://registry.example").unwrap();
    assert!(poll.starts_with("/-/v1/login/poll/"), "{done_url}");
    let pending = registry.send(Request::get(poll), "").await;
    assert_eq!(pending.status(), StatusCode::ACCEPTED);
}

#[tokio::test]
async fn a_challenged_session_can_still_sign_out() {
    let registry = Registry::start().await;
    let session = registry.session(&registry.account, None).await;
    let sign_out = Request::delete(format!("/npm/~private/-/user/token/{session}"))
        .header(header::AUTHORIZATION, bearer(&session));
    assert_eq!(registry.send(sign_out, "").await.status(), StatusCode::OK);
    let whoami = Request::get("/-/whoami").header(header::AUTHORIZATION, bearer(&session));
    assert_eq!(registry.send(whoami, "").await.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_newer_sign_in_of_the_account_lets_the_session_write_again() {
    let registry = Registry::start().await;
    let other = registry.state.inner.identity.auth.users.provision_user("bob").await.unwrap();
    let session = registry.session(&registry.account, None).await;

    for wrong in [registry.session(&other, Some(HOUR)).await, "123456".to_string()] {
        let refused = registry.create_token(&session, Some(&wrong), "{}").await;
        assert!(is_challenge(&refused), "{wrong}");
    }

    let proof = registry.session(&registry.account, Some(HOUR)).await;
    let (renewed, renewal) = registry.renew(&session, &proof).await;
    assert_eq!(renewed.status(), StatusCode::OK);
    assert!(renewal.contains(&registry.account), "{renewal}");
    assert!(renewal.contains(r#"actor="alice""#), "{renewal}");
    let again = registry.create_token(&session, None, "{}").await;
    assert_eq!(again.status(), StatusCode::OK, "the session stays writable");
    let whoami = Request::get("/-/whoami").header(header::AUTHORIZATION, bearer(&proof));
    assert_eq!(registry.send(whoami, "").await.status(), StatusCode::UNAUTHORIZED);
}

/// The renewal takes effect before the account is looked up, so its record
/// must not depend on that lookup.
#[tokio::test]
async fn a_renewal_is_audited_when_its_account_cannot_be_resolved() {
    let registry = Registry::start().await;
    let session = registry.session(&registry.account, None).await;
    let proof = registry.session(&registry.account, Some(HOUR)).await;
    registry.state.inner.identity.auth.users.delete_user(&registry.account).await.unwrap();

    let (refused, renewal) = registry.renew(&session, &proof).await;

    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert!(renewal.contains(&registry.account), "{renewal}");
    assert!(renewal.contains(r#"actor="-""#), "{renewal}");
}

#[tokio::test]
async fn a_token_from_a_session_outlives_its_write_window_only_when_read_only() {
    let registry = Registry::start().await;
    let session = registry.session(&registry.account, Some(HOUR)).await;
    let now = jiff::Timestamp::now().as_millisecond();
    let expires_in = |token: Value| {
        let expires: jiff::Timestamp = token["expires"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        (expires.as_millisecond() - now) / 1000
    };

    let read_write = registry.create_token(&session, None, "{}").await;
    assert_eq!(read_write.status(), StatusCode::OK);
    let lifetime = expires_in(json(read_write).await);
    assert!((HOUR - 5..=HOUR).contains(&lifetime), "{lifetime}");

    let read_only = registry.create_token(&session, None, r#"{"readonly":true}"#).await;
    assert_eq!(read_only.status(), StatusCode::OK);
    let lifetime = expires_in(json(read_only).await);
    assert!((24 * HOUR - 5..=24 * HOUR).contains(&lifetime), "{lifetime}");
}

#[tokio::test]
async fn a_stale_session_write_to_a_cargo_registry_keeps_the_renewal_challenge() {
    let registry = Registry::start().await;
    let invalid = registry.send(
        Request::put("/cargo/~crates/api/v1/crates/new")
            .header(header::AUTHORIZATION, "pnpr_workload_not-a-jwt"),
        "",
    )
    .await;
    assert_eq!(
        invalid.headers()[header::WWW_AUTHENTICATE],
        r#"Cargo login_url="https://registry.example/cargo/~crates/me""#,
    );

    let session = registry.session(&registry.account, None).await;
    let stale = registry.send(
        Request::put("/cargo/~crates/api/v1/crates/new").header(header::AUTHORIZATION, &session),
        "",
    )
    .await;
    assert!(is_challenge(&stale));
}
