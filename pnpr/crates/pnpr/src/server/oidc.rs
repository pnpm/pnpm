use super::{
    AppState,
    private_no_cache,
};
use axum::{
    Json,
    Router,
    extract::{
        Path,
        Query,
        State,
    },
    http::{
        HeaderMap,
        HeaderValue,
        StatusCode,
        header,
    },
    response::{
        IntoResponse,
        Redirect,
        Response,
    },
    routing::{
        get,
        post,
    },
};
use pnpr_auth::oidc::{
    HANDOFF_TTL,
    LoginReturn,
    LoginSession,
    OidcState,
};
use pnpr_error::RegistryError;
use serde::Deserialize;
use serde_json::json;

/// The web UI's page that redeems a handoff code, relative to
/// `/-/oidc/{provider}/callback`.
const UI_HANDOFF_PAGE: &str = "../../ui/sign-in/oidc";

/// Carries a handoff code from the callback to the web UI's redemption
/// request. Only the browser that signed in holds it, so a link cannot sign
/// another browser in. The name ends with the sign-in's OIDC state, its
/// `flow`, so parallel sign-ins in one browser keep their own codes.
const HANDOFF_COOKIE_PREFIX: &str = "__Host-pnpr-oidc-handoff-";

/// The browser sign-in routes. A sign-in can end in the web UI only when
/// `ui_served`.
pub(super) fn routes(ui_served: bool) -> Router<AppState> {
    Router::new()
        .route(
            "/-/oidc/{provider}/login",
            get(move |state: State<AppState>, provider: Path<String>, query: Query<LoginQuery>| {
                login(state, provider, query, ui_served)
            }),
        )
        .route("/-/oidc/{provider}/callback", get(callback))
        .route("/-/oidc/handoff", post(redeem_handoff))
        .route("/-/pnpr/v0/sign-in", get(sign_in_methods))
}

#[derive(Deserialize)]
pub(super) struct LoginQuery {
    #[serde(rename = "return")]
    returns_to: Option<String>,
}

async fn login(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    Query(query): Query<LoginQuery>,
    ui_served: bool,
) -> Response {
    let returns_to = match query.returns_to.as_deref() {
        None => LoginReturn::Token,
        Some("ui") if ui_served => LoginReturn::Ui,
        Some("ui") => return bad_request("this pnpr does not serve the web UI".to_owned()),
        Some(_) => return bad_request("return must be ui".to_owned()),
    };
    redirect_to_provider(&state.inner.identity.oidc, &provider, returns_to)
        .await
        .map_err(axum::response::IntoResponse::into_response)
        .unwrap_or_else(protect)
}

/// Send the browser to `provider` to sign in. Only this browser can finish
/// the sign-in, because the callback requires the cookie set here. `Err`
/// means the sign-in did not start, so no browser can finish it.
pub(super) async fn redirect_to_provider(
    oidc: &OidcState,
    provider: &str,
    returns_to: LoginReturn,
) -> Result<Response, RegistryError> {
    let start = oidc.start(provider, returns_to).await?;
    let response = with_cookie(
        Redirect::to(&start.url).into_response(),
        &format!(
            "__Host-pnpr-oidc-{}={}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=300",
            start.state, start.browser_secret,
        ),
    );
    Ok(protect(response))
}

#[derive(Deserialize)]
pub(super) struct Callback {
    state: String,
    code: Option<String>,
}

async fn callback(
    State(state): State<AppState>,
    Path(provider): Path<String>,
    Query(query): Query<Callback>,
    headers: HeaderMap,
) -> Response {
    if !is_valid_state(&query.state) {
        return bad_request("invalid OIDC state".to_owned());
    }
    let cookie_name = format!("__Host-pnpr-oidc-{}", query.state);
    let response = if let Some(secret) = browser_secret(&headers, &cookie_name) {
        match state.inner.identity.oidc.finish(
            &provider,
            &query.state,
            secret,
            query.code.as_deref().unwrap_or(""),
            |subject| super::scim::resolve_subject(&state, subject),
        )
        .await
        {
            Ok(session) => finish_sign_in(&state, (&provider, &query.state), session).await,
            Err(err) => err.into_response(),
        }
    } else {
        RegistryError::Unauthenticated { resource: "OIDC browser session".to_string() }
            .into_response()
    };
    with_cookie(protect(response), &expired_cookie(&cookie_name))
}

/// Where the browser lands after `session`, the sign-in `flow`, signed in:
/// the web UI, holding a handoff code in a [`HANDOFF_COOKIE_PREFIX`] cookie,
/// or a page that shows the token.
fn signed_in(oidc: &OidcState, flow: &str, session: LoginSession) -> Response {
    if session.returns_to == LoginReturn::Ui {
        return match oidc.hand_off(session) {
            Ok(code) => with_cookie(
                Redirect::to(&format!("{UI_HANDOFF_PAGE}?flow={flow}")).into_response(),
                &format!(
                    "{HANDOFF_COOKIE_PREFIX}{flow}={code}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age={}",
                    HANDOFF_TTL.as_secs(),
                ),
            ),
            Err(err) => err.into_response(),
        };
    }
    if let LoginReturn::Cli { ref login_id } = session.returns_to {
        return match oidc.fulfill_web_login(login_id, session.token) {
            Ok(()) => {
                let html = r#"<!doctype html>
<html>
<head><title>Signed In - pnpr</title><meta charset="utf-8"></head>
<body>
  <h1>Authentication successful</h1>
  <p>You may now close this browser window and return to your terminal.</p>
</body>
</html>"#;
                (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html)
                    .into_response()
            }
            Err(err) => err.into_response(),
        };
    }
    let token = session.token;
    let expires = session.expires;
    let message = format!(
        "Signed in to pnpr. Use this token as your registry's _authToken.\n\n{token}\n\nExpires at Unix time {expires}.\n",
    );
    (StatusCode::OK, message).into_response()
}

#[derive(Deserialize)]
struct HandoffQuery {
    flow: String,
}

/// `POST /-/oidc/handoff?flow=<flow>`: trades the handoff code that the
/// sign-in `flow`, started with `return=ui`, left in a
/// [`HANDOFF_COOKIE_PREFIX`] cookie for the session token.
async fn redeem_handoff(
    State(state): State<AppState>,
    Query(query): Query<HandoffQuery>,
    headers: HeaderMap,
) -> Response {
    if !is_valid_state(&query.flow) {
        return bad_request("invalid sign-in flow".to_owned());
    }
    redeem(&state.inner.identity.oidc, &query.flow, &headers)
}

fn redeem(oidc: &OidcState, flow: &str, headers: &HeaderMap) -> Response {
    let cookie_name = format!("{HANDOFF_COOKIE_PREFIX}{flow}");
    let response =
        match browser_secret(headers, &cookie_name).map(|code| oidc.redeem_handoff(code)) {
            Some(Ok(session)) => {
                Json(json!({ "token": session.token, "expires": session.expires })).into_response()
            }
            Some(Err(err)) => err.into_response(),
            None => RegistryError::Unauthenticated { resource: "OIDC handoff".to_string() }
                .into_response(),
        };
    with_cookie(protect(response), &expired_cookie(&cookie_name))
}

/// An OIDC state as pnpr issues it, safe to put in a cookie name.
pub(super) fn is_valid_state(state: &str) -> bool {
    !state.is_empty()
        && state.len() <= 128
        && state
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// `GET /-/pnpr/v0/sign-in`: the OIDC providers that offer browser sign-in.
async fn sign_in_methods(State(state): State<AppState>) -> Response {
    let providers: Vec<_> = state.inner.config.identity.auth.oidc
        .iter()
        .filter(|provider| provider.login.is_some())
        .map(|provider| json!({ "name": provider.name }))
        .collect();
    private_no_cache(Json(json!({ "oidc": providers })).into_response())
}

/// The login cookie's value, when exactly one cookie carries the name.
fn browser_secret<'h>(headers: &'h HeaderMap, cookie_name: &str) -> Option<&'h str> {
    let mut cookies = headers
        .get_all(header::COOKIE)
        .iter()
        .map(HeaderValue::to_str)
        .filter_map(Result::ok)
        .flat_map(|value| value.split(';'))
        .map(str::trim)
        .filter_map(|trimmed| trimmed.split_once('='))
        .filter(|(name, _)| *name == cookie_name);
    let secret = cookies.next().map(|(_, value)| value)?;
    cookies
        .next()
        .is_none()
        .then_some(secret)
}

fn expired_cookie(name: &str) -> String {
    format!("{name}=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0")
}

fn with_cookie(mut response: Response, cookie: &str) -> Response {
    match HeaderValue::from_str(cookie) {
        Ok(cookie) => {
            response.headers_mut().append(header::SET_COOKIE, cookie);
            response
        }
        Err(_) => {
            RegistryError::Internal { reason: "invalid OIDC cookie".to_string() }.into_response()
        }
    }
}

fn bad_request(reason: String) -> Response {
    protect(RegistryError::BadRequest { reason }.into_response())
}

pub(super) fn protect(response: Response) -> Response {
    let mut response = private_no_cache(response);
    response
        .headers_mut()
        .insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
        .headers_mut()
        .insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; frame-ancestors 'none'"),
        );
    response
        .headers_mut()
        .insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

pub(super) fn validate_workloads(
    config: &pnpr_config::Config,
    routing: &pnpr_config::RoutingConfig,
) -> Result<(), RegistryError> {
    for workload in config.identity.auth.oidc.iter().flat_map(|provider| &provider.workloads) {
        validate_single_workload(routing, workload)?;
    }
    Ok(())
}

fn validate_single_workload(
    routing: &pnpr_config::RoutingConfig,
    workload: &pnpr_config::oidc::OidcWorkload,
) -> Result<(), RegistryError> {
    if !is_hosted_npm_registry(routing, &workload.registry) || workload.packages.is_empty() {
        return Err(RegistryError::InvalidConfig {
            reason: "OIDC workloads require a hosted npm registry and explicit packages".to_string(
            ),
        });
    }
    validate_workload_packages(&workload.packages)
}

fn is_hosted_npm_registry(routing: &pnpr_config::RoutingConfig, registry: &str) -> bool {
    let Some(key) = routing.registries.addressed(registry, pnpr_registry::Ecosystem::Npm) else {
        return false;
    };
    matches!(routing.registries.get(key), Some(pnpr_registry::Registry::Hosted { .. }))
        && routing.registries.ecosystem(key) == Some(pnpr_registry::Ecosystem::Npm)
}

fn validate_workload_packages(packages: &[String]) -> Result<(), RegistryError> {
    for package in packages {
        if !matches!(
            pnpr_registry::PackagePattern::parse(package, pnpr_registry::Ecosystem::Npm),
            Ok(pnpr_registry::PackagePattern::Exact(_)),
        ) {
            return Err(RegistryError::InvalidConfig {
                reason: format!("invalid OIDC package {package:?}"),
            });
        }
    }
    Ok(())
}

/// The publish commit a workload may call besides its own packages' publish,
/// under the server root, the npm base, or its registry's address. The
/// commit is scoped to the workload's packages by [`WorkloadScope`].
const WORKLOAD_PUBLISH_ROUTE: &str = "/-/pnpr/v0/publish";

/// Where a workload stages the release archives its commit references, one
/// archive per path segment below it, under the same bases as
/// [`WORKLOAD_PUBLISH_ROUTE`].
pub(super) const WORKLOAD_ARCHIVES_ROUTE: &str = "/-/pnpr/v0/publish/archives";

pub(super) fn check_workload_request(
    workload: &pnpr_config::oidc::OidcWorkload,
    method: &axum::http::Method,
    path: &str,
) -> Result<(), RegistryError> {
    let decoded = pnpm_network::percent_decode_str(path);
    let base = pnpr_registry::Ecosystem::Npm.base_path();
    let local = pnpr_registry::Registries::local_name(&workload.registry);
    let registry_base = format!("{base}/~{local}");
    if *method == axum::http::Method::PUT
        && workload.packages
            .iter()
            .any(|package| decoded == format!("{registry_base}/{package}"))
    {
        return Ok(());
    }
    let prefixes = ["", base.as_str(), registry_base.as_str()];
    let publish = *method == axum::http::Method::PUT
        && prefixes
            .iter()
            .any(|prefix| decoded == format!("{prefix}{WORKLOAD_PUBLISH_ROUTE}"));
    // The parent is compared as sent, as the router matches it, so the
    // percent-encoded archive segment cannot stand for more than one.
    let staging = matches!(*method, axum::http::Method::PUT | axum::http::Method::HEAD)
        && path
            .rsplit_once('/')
            .is_some_and(|(parent, archive)| {
                !archive.is_empty()
                    && prefixes
                        .iter()
                        .any(|prefix| parent == format!("{prefix}{WORKLOAD_ARCHIVES_ROUTE}"))
            });
    if publish || staging {
        return Ok(());
    }
    Err(RegistryError::Forbidden {
        user: workload.identity.user_id.clone(),
        action: "use",
        resource: "workload credentials outside the configured npm publish targets".to_string(),
    })
}

/// What a request made with workload credentials may publish: the
/// workload's packages, into its hosted npm registry. A single-package
/// publish is held to it by its route ([`check_workload_request`]); a batch
/// commit checks each of its entries.
#[derive(Debug, Clone)]
pub(super) struct WorkloadScope {
    /// The serving key of the workload's registry, as a publish resolves it.
    registry: String,
    packages: Vec<String>,
    user_id: String,
}

impl WorkloadScope {
    pub(super) fn new(
        routing: &pnpr_config::RoutingConfig,
        workload: &pnpr_config::oidc::OidcWorkload,
    ) -> Self {
        let registry = routing.registries
            .addressed(&workload.registry, pnpr_registry::Ecosystem::Npm)
            .unwrap_or(&workload.registry)
            .to_string();
        WorkloadScope {
            registry,
            packages: workload.packages.clone(),
            user_id: workload.identity.user_id.clone(),
        }
    }

    /// Refuse a batch entry of another ecosystem than npm.
    pub(super) fn check_ecosystem(
        &self,
        ecosystem: pnpr_registry::Ecosystem,
    ) -> Result<(), RegistryError> {
        if ecosystem == pnpr_registry::Ecosystem::Npm {
            return Ok(());
        }
        Err(self.refusal(&format!("{ecosystem} packages")))
    }

    /// Refuse an npm entry for a package outside the workload's, or one
    /// that resolved to another registry than the workload's.
    pub(super) fn check_npm_publish(
        &self,
        source: &str,
        package: &str,
    ) -> Result<(), RegistryError> {
        if source == self.registry
            && self.packages
                .iter()
                .any(|allowed| allowed == package)
        {
            return Ok(());
        }
        Err(self.refusal(&format!("{package:?} in registry {source:?}")))
    }

    fn refusal(&self, resource: &str) -> RegistryError {
        RegistryError::Forbidden {
            user: self.user_id.clone(),
            action: "publish",
            resource: format!("{resource} with workload credentials"),
        }
    }
}

#[cfg(test)]
mod tests;

async fn finish_sign_in(
    state: &AppState,
    (provider, flow): (&str, &str),
    session: LoginSession,
) -> Response {
    let verified = async {
        let user = state.inner.identity.oidc
            .session(&session.token)?
            .ok_or_else(|| RegistryError::Unauthenticated {
                resource: "OIDC browser session".to_string(),
            })?;
        let name = super::authentication::active_account_name(state, &user.user_id).await?;
        if super::scim::is_deprovisioned(state, &user.user_id)? {
            return Err(RegistryError::Unauthenticated {
                resource: "an inactive account".to_string(),
            });
        }
        Ok((user.user_id, name))
    }
    .await;
    let stored = match verified {
        Ok(account) => {
            super::session_store::store_session(state, &session.token, session.ended.clone())
                .await
                .map(|()| account)
        }
        Err(err) => Err(err),
    };
    let (id, name) = match stored {
        Ok(account) => account,
        Err(err) => {
            state.inner.identity.oidc.revoke_session(&session.token);
            return err.into_response();
        }
    };
    let actor = crate::audit::Actor { id: &id, name: &name };
    crate::audit!(
        actor,
        "auth.sign_in",
        method = "oidc",
        provider = %provider,
        "signed in",
    );
    signed_in(&state.inner.identity.oidc, flow, session)
}
