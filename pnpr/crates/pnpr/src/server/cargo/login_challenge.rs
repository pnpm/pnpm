//! The `WWW-Authenticate: Cargo login_url=...` challenge on a 401.

use super::{
    super::{
        AppState,
        ecosystem::{
            addressed_registry,
            registry_endpoint,
            registry_requires_auth,
        },
    },
    ECOSYSTEM,
};
use axum::{
    http::{
        HeaderValue,
        StatusCode,
        header,
    },
    response::Response,
};

/// On a 401, tell `cargo` where to send the user to log in, the way the npm
/// surface's `WWW-Authenticate: Bearer` does: `Cargo login_url="<base>/me"`
/// on the base the client addressed, for a registry that is not publicly
/// readable. Runs inside the request's pinned routing scope (see
/// [`crate::server::authentication::authenticate`]), so the registry lookup sees the
/// same graph the handlers did; the authentication layer also calls it, so
/// 401s it rejects carry the challenge too.
/// A 401 that already carries a challenge, such as the session-renewal `otp`,
/// keeps it.
pub(in crate::server) fn challenge_on_401(
    state: &AppState,
    path: &str,
    mut response: Response,
) -> Response {
    if response.status() == StatusCode::UNAUTHORIZED
        && !response.headers().contains_key(header::WWW_AUTHENTICATE)
        && let Some(challenge) = login_challenge(state, path)
        && let Ok(value) = HeaderValue::from_str(&challenge)
    {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

/// The `WWW-Authenticate` value for a 401 under the Cargo base, when the
/// addressed registry requires authentication. `None` for a publicly readable
/// registry or a path outside the Cargo surface.
fn login_challenge(state: &AppState, path: &str) -> Option<String> {
    let rest = path
        .strip_prefix(&ECOSYSTEM.base_path())
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))?;
    let registry = match rest.strip_prefix("/~") {
        Some(tail) => {
            let name = tail
                .split('/')
                .next()
                .unwrap_or_default();
            let name = percent_encoding::percent_decode_str(name).decode_utf8().ok()?;
            if !pnpr_package_name::is_safe_path_segment(&name) {
                return None;
            }
            Some(name.into_owned())
        }
        None => None,
    };
    let target = addressed_registry(state, registry.as_deref(), ECOSYSTEM)?;
    if !registry_requires_auth(state, &target, ECOSYSTEM) {
        return None;
    }
    let base = registry_endpoint(state, ECOSYSTEM, registry.as_deref());
    Some(format!(r#"Cargo login_url="{base}/me""#))
}
