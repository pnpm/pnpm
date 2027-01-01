//! OCI bearer tokens issued from a browser session.

use super::{
    HOUR,
    Registry,
    bearer,
    json,
};
use axum::http::{
    Method,
    Request,
    StatusCode,
    header,
};
use base64::{
    Engine as _,
    engine::general_purpose::{
        STANDARD,
        URL_SAFE_NO_PAD,
    },
};
use pnpr_auth::oidc::{
    OidcState,
    SessionRecord,
};
use serde_json::Value;

const TOKEN_ENDPOINT: &str =
    "/oci/~images/v2/token?service=pnpr&scope=repository:acme/app:pull,push";
const TAGS: &str = "/oci/~images/v2/acme/app/tags/list";
const UPLOADS: &str = "/oci/~images/v2/acme/app/blobs/uploads/";

impl Registry {
    /// Exchange `session` for an OCI token, as `docker` does with the
    /// password it was given.
    async fn exchange(&self, session: &str) -> String {
        let basic = format!("Basic {}", STANDARD.encode(format!("alice:{session}")));
        let request = Request::get(TOKEN_ENDPOINT).header(header::AUTHORIZATION, basic);
        let response = self.send(request, "").await;
        assert_eq!(response.status(), StatusCode::OK);
        json(response).await["token"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn status(&self, method: Method, path: &str, token: &str) -> StatusCode {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, bearer(token));
        self.send(request, "").await.status()
    }

    /// Close the write window of `session`.
    fn close_write_window(&self, session: &str) {
        let oidc = &self.state.inner.identity.oidc;
        let key = OidcState::session_key(session);
        let (user, limits) = oidc.session_by_key(&key).unwrap();
        let writes_until = jiff::Timestamp::now().as_second() - 1;
        let record = SessionRecord { key, user, expires: limits.expires, writes_until };
        oidc.admit_session(record, u64::MAX);
    }
}

fn granted_actions(token: &str) -> Value {
    let (payload, _) = token
        .strip_prefix("pnpr_oci_")
        .unwrap()
        .split_once('.')
        .unwrap();
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap();
    claims["scopes"]["acme/app"].clone()
}

#[tokio::test]
async fn a_session_is_exchanged_for_a_token_that_pulls_and_pushes() {
    let registry = Registry::start().await;
    let session = registry.session(&registry.account, Some(HOUR)).await;

    let token = registry.exchange(&session).await;

    assert_eq!(granted_actions(&token), serde_json::json!(["pull", "push"]));
    // The repository does not exist yet, which only a permitted read learns.
    assert_eq!(registry.status(Method::GET, TAGS, &token).await, StatusCode::NOT_FOUND);
    assert_eq!(registry.status(Method::POST, UPLOADS, &token).await, StatusCode::ACCEPTED);
}

#[tokio::test]
async fn a_session_past_its_write_window_is_granted_only_pull() {
    let registry = Registry::start().await;
    let session = registry.session(&registry.account, None).await;

    let token = registry.exchange(&session).await;

    assert_eq!(granted_actions(&token), serde_json::json!(["pull"]));
    assert_eq!(registry.status(Method::GET, TAGS, &token).await, StatusCode::NOT_FOUND);
    assert_eq!(registry.status(Method::POST, UPLOADS, &token).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_token_stops_pushing_when_the_write_window_of_its_session_closes() {
    let registry = Registry::start().await;
    let session = registry.session(&registry.account, Some(HOUR)).await;
    let token = registry.exchange(&session).await;

    registry.close_write_window(&session);

    assert_eq!(registry.status(Method::POST, UPLOADS, &token).await, StatusCode::FORBIDDEN);
    assert_eq!(registry.status(Method::GET, TAGS, &token).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_token_ends_with_its_session() {
    let registry = Registry::start().await;
    let session = registry.session(&registry.account, Some(HOUR)).await;
    let token = registry.exchange(&session).await;

    crate::server::session_store::end_session(&registry.state, &session).await.unwrap();

    assert_eq!(registry.status(Method::GET, TAGS, &token).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_token_ends_with_the_account_of_its_session() {
    let registry = Registry::start().await;
    let session = registry.session(&registry.account, Some(HOUR)).await;
    let token = registry.exchange(&session).await;

    registry.state.inner.identity.auth.users.delete_user(&registry.account).await.unwrap();

    assert_eq!(registry.status(Method::GET, TAGS, &token).await, StatusCode::UNAUTHORIZED);
}
