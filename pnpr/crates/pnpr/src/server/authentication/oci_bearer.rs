//! The caller of a request made with an OCI bearer token, which acts for the
//! credential it was issued from: a pnpr token or a browser session.

use std::net::IpAddr;

use axum::{
    http::Method,
    response::{
        IntoResponse,
        Response,
    },
};
use pnpr_auth::{
    TokenRecord,
    oidc::{
        SessionLimits,
        SessionUser,
    },
};
use pnpr_error::RegistryError;
use pnpr_policy::Identity;

use super::{
    Credential,
    accounts::account_identity,
};
use crate::server::{
    AppState,
    oci::tokens,
    restrictions::{
        check_token_restrictions,
        is_write_request,
    },
    team_directory::session_identity,
};

/// The identity an OCI bearer token carries and the kind of credential it was
/// issued from, or `None` when the credential is not one of pnpr's own bearer
/// tokens and the ordinary backend lookup should decide instead.
pub(super) async fn bearer_token_caller(
    state: &AppState,
    raw: &str,
    method: &Method,
    path: &str,
    client_ip: Option<IpAddr>,
) -> Result<Option<(Identity, Credential)>, Response> {
    let rejected = || tokens::rejected(state, path, method);
    let claims = match tokens::decode(state, raw) {
        Ok(Some(claims)) => claims,
        Ok(None) => return Ok(None),
        Err(RegistryError::Unauthenticated { .. }) => return Err(rejected()),
        Err(err) => return Err(err.into_response()),
    };
    if !claims.permits(path, method) {
        return Err(rejected());
    }
    let Some(parent) = claims.parent.as_ref() else {
        return Ok(Some((Identity::Anonymous, Credential::Token)));
    };
    if let Some(session) = state.inner.identity.oidc.session_by_key(parent) {
        let identity = session_caller(state, session, method, path).await
            .map_err(IntoResponse::into_response)?
            .ok_or_else(rejected)?;
        return Ok(Some((identity, Credential::Session)));
    }
    let record = owned_parent(state, parent).await
        .map_err(IntoResponse::into_response)?
        .ok_or_else(rejected)?;
    check_token_restrictions(&record, method, path, client_ip)
        .map_err(IntoResponse::into_response)?;
    state.inner.identity.last_used.record(parent, record.last_used_at);
    let identity =
        account_identity(state, &record.user_id).await.map_err(IntoResponse::into_response)?;
    Ok(Some((identity, Credential::Token)))
}

/// The identity of the browser session an OCI bearer token was issued from, or
/// `None` once its account is inactive. A session past its write window is held
/// to reads.
async fn session_caller(
    state: &AppState,
    (user, limits): (SessionUser, SessionLimits),
    method: &Method,
    path: &str,
) -> Result<Option<Identity>, RegistryError> {
    let users = &state.inner.identity.auth.users;
    let Some(name) = users.active_account_name(&user.user_id).await? else {
        return Ok(None);
    };
    if limits.writes_until.is_none() && is_write_request(method, path) {
        return Err(RegistryError::Forbidden {
            user: name,
            action: "write with",
            resource: "a browser session that needs a new sign-in".to_string(),
        });
    }
    Ok(Some(session_identity(state, user, name)))
}

/// The token an OCI bearer token was issued from, while its owner is still an
/// account, as [`pnpr_auth::TokenBackend::lookup_record`] requires of a token
/// sent directly.
async fn owned_parent(state: &AppState, key: &str) -> Result<Option<TokenRecord>, RegistryError> {
    let auth = &state.inner.identity.auth;
    let Some(record) = auth.tokens.find_by_key(key).await? else {
        return Ok(None);
    };
    let now = pnpr_auth::unix_millis();
    if record.expires_at.is_some_and(|exp| exp <= now) {
        return Ok(None);
    }
    let owned = auth.users.active_account_name(&record.user_id).await?.is_some();
    Ok(owned.then_some(record))
}
