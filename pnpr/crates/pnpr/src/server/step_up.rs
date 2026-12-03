//! A browser session writes for a limited time after its sign-in and reads
//! for the rest of its lifetime (`auth.oidc[].login.sessionLifetime`). A
//! write past that time is answered with the web-auth challenge npm clients
//! complete on their own: they send the user to sign in again and repeat the
//! request with the new session in `npm-otp`, which renews the first one.

use axum::{
    Json,
    extract::{
        ConnectInfo,
        Request,
    },
    http::{
        HeaderValue,
        Method,
        StatusCode,
        header,
    },
    response::{
        IntoResponse,
        Response,
    },
};
use pnpr_registry::Ecosystem;
use serde_json::json;

use super::{
    AppState,
    ClientIp,
    PeerAddr,
    oidc::WORKLOAD_ARCHIVES_ROUTE as ARCHIVES_ROUTE,
    private_no_cache,
    restrictions::{
        is_write_request,
        strip_registry_prefix,
    },
    web_login::start_web_login,
};

#[cfg(test)]
mod tests;

/// The header an npm client repeats a challenged request with, carrying the
/// token its web login returned.
const PROOF_HEADER: &str = "npm-otp";

/// Refuse `request` when the browser session `raw` can only read and the
/// request [needs a recent sign-in](needs_recent_sign_in). The refusal is the
/// challenge. A request that proves a newer sign-in of the same account
/// renews the session and passes. `Ok` then holds the account ID of the
/// renewed session.
///
/// The path is checked first, so a read costs no session lookup here.
pub(super) fn require_writable_session(
    state: &AppState,
    raw: &str,
    request: &Request,
) -> Result<Option<String>, Response> {
    if !needs_recent_sign_in(request.method(), request.uri().path()) {
        return Ok(None);
    }
    let oidc = &state.inner.identity.oidc;
    let can_only_read =
        oidc.session_limits(raw).is_some_and(|limits| limits.writes_until.is_none());
    if !can_only_read {
        return Ok(None);
    }
    let proof = request
        .headers()
        .get(PROOF_HEADER)
        .map(HeaderValue::to_str)
        .and_then(Result::ok)
        .map(str::trim);
    proof
        .and_then(|proof| oidc.renew_session_writes(raw, proof))
        .map(Some)
        .ok_or_else(|| challenge(state, raw, request))
}

/// Whether a session must have signed in recently to make the request: every
/// [write](is_write_request), except the ones a session that can only read
/// still needs.
///
/// - [Signing in and out](signs_in_or_out).
/// - [Staging an archive](stages_archive), which publishes nothing until a
///   commit, itself a write, references it.
///
/// The exceptions match the exact shape of their routes, so no other route
/// that takes a path parameter can be reached through them.
fn needs_recent_sign_in(method: &Method, path: &str) -> bool {
    if !is_write_request(method, path) {
        return false;
    }
    let path = strip_registry_prefix(strip_npm_base(path));
    !signs_in_or_out(method, path) && !stages_archive(method, path)
}

/// `path` without the npm base, when it is under it.
fn strip_npm_base(path: &str) -> &str {
    path.strip_prefix(Ecosystem::Npm.base_path().as_str())
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
        .unwrap_or(path)
}

/// Whether the request starts a web login, logs in with a password, or
/// revokes a token: `POST /-/v1/login`, `PUT /-/user/{user}`, and
/// `DELETE /-/user/token/{token}`.
fn signs_in_or_out(method: &Method, path: &str) -> bool {
    if path == "/-/v1/login" {
        return *method == Method::POST;
    }
    let Some(tail) = path.strip_prefix("/-/user/") else {
        return false;
    };
    match tail.split_once('/') {
        None => *method == Method::PUT && !tail.is_empty(),
        Some(("token", token)) => *method == Method::DELETE && is_one_segment(token),
        Some(_) => false,
    }
}

/// Whether the request uploads one archive under [`ARCHIVES_ROUTE`].
fn stages_archive(method: &Method, path: &str) -> bool {
    *method == Method::PUT
        && path
            .strip_prefix(ARCHIVES_ROUTE)
            .and_then(|archive| archive.strip_prefix('/'))
            .is_some_and(is_one_segment)
}

fn is_one_segment(tail: &str) -> bool {
    !tail.is_empty() && !tail.contains('/')
}

/// The `401` that starts a web login for the holder of the session `raw` to
/// sign in again with.
fn challenge(state: &AppState, raw: &str, request: &Request) -> Response {
    let client_ip = request
        .extensions()
        .get::<ClientIp>()
        .map(|ClientIp(ip)| *ip);
    let peer_ip = request
        .extensions()
        .get::<ConnectInfo<PeerAddr>>()
        .map(|info| info.0.0.ip());
    let login = match start_web_login(state, None, Some(raw), (client_ip, peer_ip)) {
        Ok(login) => login,
        Err(refusal) => return refusal,
    };
    let body = json!({
        "error": "This session can no longer write. Sign in again to continue.",
        "authUrl": login.login_url,
        "doneUrl": login.done_url,
    });
    private_no_cache(
        (
            StatusCode::UNAUTHORIZED,
            [
                (header::WWW_AUTHENTICATE, HeaderValue::from_static("otp")),
                (header::HeaderName::from_static("npm-notice"), login.notice),
            ],
            Json(body),
        )
            .into_response(),
    )
}
