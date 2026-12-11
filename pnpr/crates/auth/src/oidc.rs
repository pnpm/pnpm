pub use handoffs::HANDOFF_TTL;
pub use sessions::{
    LoginReturn,
    LoginSession,
    SessionLimits,
};
pub use stored_sessions::SessionRecord;
pub use web_login::{
    WEB_LOGIN_TTL,
    WebLoginPoll,
    WebLoginTokens,
};

mod workload_verification;

mod groups;
mod handoffs;
mod sessions;
mod stored_sessions;
mod web_login;
use sessions::BrowserSessions;

mod provider_config;
use provider_config::{
    build_providers,
    secure_url,
};

mod workload;
use workload::{
    bound_user,
    match_workload_binding,
    token_payload,
    token_verifier,
    verify_workload,
};

mod network;

mod login_client;

mod pending_login;
use pending_login::PendingLogin;

mod provider_metadata;
use provider_metadata::{
    MetadataCache,
    MetadataFreshness,
};

mod transport;

use base64::{
    Engine as _,
    engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL_SAFE_NO_PAD,
};
use jiff::Timestamp;
use openidconnect::{
    AccessTokenHash,
    AuthType,
    AuthorizationCode,
    ClientId,
    ClientSecret,
    CsrfToken,
    EndpointMaybeSet,
    EndpointNotSet,
    EndpointSet,
    HttpRequest,
    HttpResponse,
    IssuerUrl,
    JsonWebKeySetUrl,
    Nonce,
    OAuth2TokenResponse,
    PkceCodeChallenge,
    PkceCodeVerifier,
    RedirectUrl,
    TokenResponse,
    core::{
        CoreAuthenticationFlow,
        CoreClient,
        CoreClientAuthMethod,
        CoreIdToken,
        CoreIdTokenVerifier,
        CoreJsonWebKeySet,
        CoreJwsSigningAlgorithm,
        CoreProviderMetadata,
        CoreTokenResponse,
    },
};
use p256::ecdsa::{
    Signature,
    SigningKey,
};
use pnpr_config::oidc::{
    OidcBinding,
    OidcLogin,
    OidcProvider,
    OidcTeamGrant,
    OidcWorkload,
};
use pnpr_error::{
    RegistryError,
    Result,
};
use serde::{
    Deserialize,
    Serialize,
};
use serde_json::Value;
use std::{
    collections::{
        HashMap,
        HashSet,
        VecDeque,
    },
    sync::Mutex,
    time::{
        Duration,
        Instant,
    },
};
use tokio::sync::{
    Mutex as AsyncMutex,
    Semaphore,
};
use url::Url;

const MAX_ENTRIES: usize = 1024;
const LOGIN_TTL: Duration = Duration::from_mins(5);
const SESSION_PREFIX: &str = "pnpr_oidc_";

pub struct OidcState {
    providers: HashMap<String, Provider>,
    http: reqwest::Client,
    public_url: String,
    state_key: SigningKey,
    consumed: Mutex<HashMap<String, i64>>,
    attempts: Mutex<VecDeque<String>>,
    exchanges: Semaphore,
    browser: BrowserSessions,
}

struct Provider {
    config: OidcProvider,
    metadata: AsyncMutex<MetadataCache>,
    refresh: AsyncMutex<()>,
}

/// A workload credential that verified: the binding that matched, and the
/// issuer the token named, which the matching provider is configured with.
#[derive(Debug, Clone)]
pub struct VerifiedWorkload {
    pub issuer: String,
    pub workload: OidcWorkload,
}

/// Who a browser session signed in as.
#[derive(Debug, Clone)]
pub struct SessionUser {
    pub user_id: String,
    /// The team grants the session's groups claim earned at sign-in.
    pub teams: Vec<OidcTeamGrant>,
    /// What bound the sign-in to the account. `None` only for a session no
    /// sign-in issued.
    pub binding: Option<SessionBinding>,
}

/// The provider a session signed in through and the subject it verified,
/// which a stored session is checked against when it is read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBinding {
    pub provider: String,
    /// The provider's issuer, which a provider that keeps its name can
    /// change.
    pub issuer: String,
    pub subject: String,
    /// Whether the SCIM directory bound the subject to the account, and not
    /// a `login.users` entry of the provider.
    pub through_scim: bool,
}

pub struct LoginStart {
    pub url: String,
    pub state: String,
    pub browser_secret: String,
}

impl OidcState {
    pub fn new(configs: &[OidcProvider], public_url: &str) -> Result<Self> {
        let providers = build_providers(configs, public_url)?;
        let state_key =
            SigningKey::from_bytes((&super::fresh_secret()).into()).map_err(|_| unavailable())?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(network::public_resolver())
            .tls_certs_merge(pnpm_network::bundled_root_certs().iter().cloned())
            .timeout(Duration::from_secs(10))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| unavailable())?;
        Ok(Self {
            providers,
            http,
            public_url: public_url.trim_end_matches('/').to_string(),
            state_key,
            consumed: Mutex::new(HashMap::new()),
            attempts: Mutex::new(VecDeque::new()),
            exchanges: Semaphore::new(16),
            browser: BrowserSessions::default(),
        })
    }

    pub async fn start(&self, provider_name: &str, returns_to: LoginReturn) -> Result<LoginStart> {
        let provider = self.providers.get(provider_name).ok_or(RegistryError::NotFound)?;
        if provider.config.login.is_none() {
            return Err(RegistryError::NotFound);
        }
        let metadata = self.metadata(provider, MetadataFreshness::Cached).await?;
        let client = self.login_client(provider, metadata.login.clone().ok_or_else(unavailable)?)?;
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let (url, state, nonce) = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                CsrfToken::new_random,
                Nonce::new_random,
            )
            .set_pkce_challenge(challenge)
            .url();
        #[expect(
            clippy::cast_possible_wrap,
            reason = "the TTL is a constant far below `i64::MAX` seconds"
        )]
        let pending = PendingLogin {
            provider: provider_name.to_string(),
            nonce: nonce.secret().clone(),
            verifier: verifier.secret().clone(),
            state_hash: super::sha256_hex(state.secret().as_bytes()),
            expires: Timestamp::now().as_second() + LOGIN_TTL.as_secs() as i64,
            returns_to,
        };
        let browser_secret = self.seal_login(&pending)?;
        Ok(LoginStart { url: url.to_string(), state: state.secret().clone(), browser_secret })
    }

    #[expect(
        clippy::missing_panics_doc,
        reason = "the consumed-login lock guards a map whose updates do not panic"
    )]
    pub async fn finish<SubjectBinding: AsRef<str>>(
        &self,
        provider_name: &str,
        state: &str,
        browser_secret: &str,
        code: &str,
        resolve_subject: impl FnOnce(&str) -> Result<SubjectBinding>,
    ) -> Result<LoginSession> {
        let login = self.open_login(browser_secret)?;
        self.validate_pending_login(&login, provider_name, state, code)?;
        let _exchange = self.exchanges.try_acquire().map_err(|_| unavailable())?;
        self.record_attempt(&login.state_hash)?;
        let provider = self.providers.get(provider_name).ok_or_else(rejected)?;
        let metadata = self.metadata(provider, MetadataFreshness::Cached).await?;
        let response = self
            .login_client(provider, metadata.login.clone().ok_or_else(unavailable)?)?
            .exchange_code(AuthorizationCode::new(code.to_string()))
            .map_err(|_| rejected())?
            .set_pkce_verifier(PkceCodeVerifier::new(login.verifier))
            .request_async(self)
            .await
            .map_err(|_| rejected())?;
        let token = response.id_token().ok_or_else(rejected)?;
        let expiration = self.verified_expiration(
            provider,
            &metadata.jwks,
            &response,
            token,
            &Nonce::new(login.nonce),
        )
        .await?;
        let user = bound_user(&provider.config, token, resolve_subject)?;
        let now = Timestamp::now().as_second();
        if login.expires <= now {
            return Err(rejected());
        }
        let mut consumed = self.consumed.lock().expect("OIDC consumed mutex poisoned");
        consumed.retain(|_, expires| *expires > now);
        if consumed.contains_key(&login.state_hash) || consumed.len() >= MAX_ENTRIES {
            return Err(rejected());
        }
        let lifetime = provider.config.login
            .as_ref()
            .map_or(OidcLogin::DEFAULT_SESSION_LIFETIME, |login| login.session_lifetime);
        let session = self.prepare_session(user, expiration, lifetime, login.returns_to)?;
        consumed.insert(login.state_hash, login.expires);
        Ok(session)
    }

    /// Verify the ID token against the provider's keys, refreshing them once
    /// when the cached keys reject it, and check the access token hash it
    /// carries. Returns the verified claims' expiration.
    async fn verified_expiration(
        &self,
        provider: &Provider,
        jwks: &CoreJsonWebKeySet,
        response: &CoreTokenResponse,
        token: &CoreIdToken,
        nonce: &Nonce,
    ) -> Result<i64> {
        let mut verifier = token_verifier(&provider.config, jwks)?;
        if token.claims(&verifier, nonce).is_err() {
            verifier = token_verifier(
                &provider.config,
                &self.metadata(provider, MetadataFreshness::Refetched).await?.jwks,
            )?;
        }
        let claims = token.claims(&verifier, nonce).map_err(|_| rejected())?;
        if let Some(expected) = claims.access_token_hash() {
            let actual = AccessTokenHash::from_token(
                response.access_token(),
                token.signing_alg().map_err(|_| rejected())?,
                token.signing_key(&verifier).map_err(|_| rejected())?,
            )
            .map_err(|_| rejected())?;
            if actual != *expected {
                return Err(rejected());
            }
        }
        Ok(claims.expiration().timestamp())
    }
}

fn random_secret() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| unavailable())?;
    Ok(BASE64_URL_SAFE_NO_PAD.encode(bytes))
}

fn invalid_config(reason: String) -> RegistryError {
    RegistryError::InvalidConfig { reason }
}

fn rejected() -> RegistryError {
    RegistryError::Unauthenticated { resource: "OIDC credentials".to_string() }
}

fn unavailable() -> RegistryError {
    RegistryError::Internal { reason: "OIDC provider unavailable".to_string() }
}

#[cfg(test)]
mod tests;
