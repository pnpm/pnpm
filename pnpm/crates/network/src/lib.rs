pub(crate) use pnpm_process as process;

#[cfg(target_family = "wasm")]
extern crate pnpm_http as reqwest;

pub use address_guard::{
    AddressGuard,
    GuardedDnsResolver,
    is_public_address,
};
pub use auth::{
    AuthHeaders,
    AuthHeadersByScope,
    DEFAULT_REGISTRY_SCOPE,
    LocalFetch,
    LocalResponse,
    MetadataCacheScope,
    RedirectScope,
    UpstreamRouteHook,
    base64_encode,
    base64_encode_bytes,
    has_http_scheme,
    hide_auth_information,
    is_url_secure_for_credentials,
    nerf_dart,
    normalize_auth_key,
    redact_and_sanitize,
    redact_and_sanitize_multiline,
    redact_npm_auth_key,
    redact_specifier_for_display,
    redact_url_credentials,
    redact_url_for_display,
    redirect_auth,
    strip_insecure_url_credentials,
};
pub use certificates::bundled_root_certs;
pub use client_builder::{
    default_network_concurrency,
    native_dns_resolver,
};
pub use error_chain::{
    is_permanent_error,
    redact_request_error,
    walk_reqwest_chain,
};
pub use limited_body::{
    BodyChunks,
    LimitedBody,
    read_limited_body,
    read_limited_self_delimiting_body,
    read_self_delimiting_body,
};
pub use npm_notices::npm_notices;
pub use package_request::PackageRequest;
pub use proxy::{
    NoProxySetting,
    ProxyConfig,
    ProxyError,
};
pub use redirect_guard::{
    RedirectGuard,
    is_blocked_redirect,
    origins_redirect_guard,
};
pub use requests::{
    HeadError,
    ScopedGetOptions,
};
pub use retry::{
    RetryOpts,
    retry_async,
    send_with_retry,
    send_with_retry_at_priority,
    should_retry_status,
};
pub use tls::{
    PerRegistryTls,
    RegistryTls,
    TlsConfig,
    TlsError,
};
pub use token_helper::{
    TokenHelperOutput,
    TokenHelperRunner,
};
pub use url_encoding::{
    canonicalize_npm_registry_url,
    encode_package_name,
    encode_uri_component,
    escaped_package_name,
    normalize_registry_url,
    percent_decode_str,
};

mod address_guard;
mod auth;
mod error_chain;
mod host_socket_limit;
mod limited_body;
mod npm_notices;
mod origin_gate;
mod package_request;
mod priority_semaphore;
mod proxy;
mod redirect_guard;
mod registry_limit;
mod retry;
#[cfg(test)]
mod tests;
mod tls;
mod token_helper;

mod url_encoding;

use host_socket_limit::HostSocketLimit;
use origin_gate::{
    OriginLimits,
    OriginPermit,
};
use priority_semaphore::{
    Permit,
    PrioritySemaphore,
};
use proxy::{
    NoProxyMatcher,
    parse_proxy_url,
    strip_userinfo,
};
use registry_limit::RegistryLimits;
#[cfg(not(target_family = "wasm"))]
use reqwest::dns::Addrs;
use reqwest::{
    Certificate,
    Client,
    Identity,
    Proxy,
    dns::{
        Name,
        Resolve,
        Resolving,
    },
    header::{
        HeaderMap,
        HeaderValue,
        USER_AGENT,
    },
};
use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    ops::Deref,
    sync::{
        Arc,
        LazyLock,
    },
    time::{
        Duration,
        Instant,
    },
};
use tokio::sync::Semaphore;

/// Fallback `User-Agent` for the install client's no-config
/// constructors ([`ThrottledClient::new_for_installs`]) and for the case where a
/// configured user-agent string cannot be encoded as an HTTP header
/// value.
///
/// Production installs override this with the value resolved by
/// `pnpm-config` (`userAgent`, defaulting to the
/// `pnpm/<version> npm/? node/? <platform> <arch>` format). The leading
/// `pnpm` token is what UA-keyed allow / rate-limit rules expect, so any
/// rule that lets pnpm through also lets this build through.
///
/// A default `reqwest::Client` sends *no* User-Agent at all, which
/// some registry CDNs and corporate WAFs treat as a bot signature and
/// either block at the edge or terminate mid-handshake (surfacing as a
/// generic "error sending request for url" with no body to look at).
/// The install client therefore always sends one.
pub const DEFAULT_USER_AGENT: &str = "pnpm";

/// Permit priority used by [`ThrottledClient::acquire`] /
/// [`ThrottledClient::acquire_for_url`] for callers that don't pass an
/// explicit one. Marks the request as latency class (packument and
/// other metadata fetches that gate resolution progress) served FIFO
/// and preferred over size-prioritized downloads beyond the downloads'
/// reserved share of the pool (see the priority semaphore module
/// docs for the grant policy).
pub const UNPRIORITIZED: u64 = u64::MAX;

/// Priority sentinel for the background class: metadata fetches whose
/// deadline is the end of the install rather than the next resolution
/// step, the lockfile-verification fan-out. A background request is
/// granted a slot only when no [`UNPRIORITIZED`] (latency-class)
/// request is queued, so bulk verification never queue-jumps the
/// resolver's critical-path packument fetches (see the
/// priority semaphore module docs for the full grant policy).
pub const BACKGROUND: u64 = u64::MAX - 1;

/// Highest priority a throughput-class (download) request may carry.
/// Callers that derive a priority from untrusted size hints must clamp
/// to this, so a saturated estimate can never collide with the
/// [`BACKGROUND`] or [`UNPRIORITIZED`] sentinels and change the
/// request's class.
pub const MAX_THROUGHPUT_PRIORITY: u64 = BACKGROUND - 1;

/// Default network-inactivity timeout in milliseconds: the
/// `fetchTimeout` default of `60000`. Source of truth for
/// `pnpm-config`'s `default_fetch_timeout`.
pub const DEFAULT_FETCH_TIMEOUT_MS: u64 = 60_000;

/// Default slow-metadata-request warning threshold in milliseconds: the
/// `fetchWarnTimeoutMs` default of `10000`.
pub const DEFAULT_FETCH_WARN_TIMEOUT_MS: u64 = 10_000;

/// Default minimum average tarball download speed in KiB/s: the
/// `fetchMinSpeedKiBps` default of `50`.
pub const DEFAULT_FETCH_MIN_SPEED_KI_BPS: u64 = 50;

/// Default ceiling, in bytes, on the summed size of the files one package
/// archive may unpack to: the `maxTarballUnpackedSize` default of 4 GiB.
pub const DEFAULT_MAX_TARBALL_UNPACKED_SIZE: u64 = 4 * 1024 * 1024 * 1024;

/// Default socket limit per host/origin when `maxSockets` is not explicitly configured
/// (used for proxied connections, matching undici / pnpm v11).
pub const DEFAULT_MAX_SOCKETS: usize = 50;

/// Tunable network knobs threaded into the install client: the
/// `networkConcurrency`, `fetchTimeout`, `fetchWarnTimeoutMs`,
/// `fetchMinSpeedKiBps`, and `userAgent` settings.
/// `pnpm-config` owns their defaults and override sources
/// (`pnpm-workspace.yaml`, `PNPM_CONFIG_*`, CLI flags) and hands the
/// resolved values here.
#[derive(Debug, Clone)]
pub struct NetworkSettings {
    /// Maximum number of concurrent in-flight network requests, the
    /// semaphore size. Default: [`default_network_concurrency`].
    pub network_concurrency: usize,

    /// How long a request may make no progress before it fails, applied
    /// as both reqwest's read timeout and its connect timeout. A
    /// download that keeps receiving data runs as long as it needs.
    /// Default: [`DEFAULT_FETCH_TIMEOUT_MS`].
    pub fetch_timeout: Duration,

    /// Successful metadata requests slower than this emit a warning.
    /// Default: [`DEFAULT_FETCH_WARN_TIMEOUT_MS`].
    pub fetch_warn_timeout: Duration,

    /// Successful tarball downloads whose average speed falls below this
    /// value emit a warning. Default: [`DEFAULT_FETCH_MIN_SPEED_KI_BPS`].
    pub fetch_min_speed_ki_bps: u64,

    /// Value of the `User-Agent` header sent on every request.
    /// Default: [`DEFAULT_USER_AGENT`].
    pub user_agent: String,

    /// The `networkConcurrency` of each `registries` entry that sets one,
    /// keyed by registry URL. Caps the requests in flight to that registry's
    /// origin, within [`Self::network_concurrency`]. Default: empty.
    pub network_concurrency_by_registry: BTreeMap<String, NonZeroUsize>,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        NetworkSettings {
            network_concurrency: default_network_concurrency(),
            fetch_timeout: Duration::from_millis(DEFAULT_FETCH_TIMEOUT_MS),
            fetch_warn_timeout: Duration::from_millis(DEFAULT_FETCH_WARN_TIMEOUT_MS),
            fetch_min_speed_ki_bps: DEFAULT_FETCH_MIN_SPEED_KI_BPS,
            user_agent: DEFAULT_USER_AGENT.to_string(),
            network_concurrency_by_registry: BTreeMap::new(),
        }
    }
}

/// Wrapper around [`Client`] with a concurrent request limit enforced
/// by a priority-ordered semaphore.
///
/// Holds a default [`Client`] for the top-level proxy / TLS config
/// plus an optional map of per-registry clients keyed by nerf-darted
/// URI. [`Self::acquire_for_url`] picks the right client based on the
/// request URL (a 5-step fallback), and [`Self::acquire`] always uses
/// the default client. The semaphore is shared across both, bounding
/// the total
/// concurrent socket count regardless of which registry a request
/// targets.
///
/// When the pool saturates, freed slots are granted by the class policy
/// in the priority semaphore module docs.
#[derive(Debug)]
pub struct ThrottledClient {
    semaphore: PrioritySemaphore,
    default_clients: ClientSet,
    /// Per-registry clients keyed by nerf-darted URI. Empty when no
    /// `//host/:cert=…` / `:key=…` / `:ca=…` / `:cafile=…` /
    /// `:certfile=…` / `:keyfile=…` `.npmrc` entries are present,
    /// in which case `acquire_for_url` short-circuits to the default
    /// client without paying the routing cost.
    per_registry: tls::PerRegistryMap<ClientSet>,
    /// Per-origin socket cap (the `maxSockets` setting), proxy socket cap,
    /// and the cap a fetch timeout lowers to one request.
    origin_limits: OriginLimits,
    /// Effective proxy routing configuration used to determine socket origin.
    proxy_routing: ProxyRouting,
    fetch_warn_timeout: Duration,
    fetch_min_speed_ki_bps: u64,
    warning_handler: std::sync::RwLock<fn(&str)>,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct ProxyRouting {
    pub(crate) https: Option<reqwest::Url>,
    pub(crate) http: Option<reqwest::Url>,
    pub(crate) no_proxy: Arc<NoProxyMatcher>,
}

impl ProxyRouting {
    pub(crate) fn effective_socket_origin(&self, target_url: &str) -> Option<(String, bool)> {
        let parsed = reqwest::Url::parse(target_url).ok()?;
        if !self.no_proxy.matches_url(&parsed) {
            if parsed.scheme() == "https"
                && let Some(proxy) = &self.https
            {
                return origin_of_url(proxy).map(|orig| (orig, true));
            }
            if parsed.scheme() == "http"
                && let Some(proxy) = &self.http
            {
                return origin_of_url(proxy).map(|orig| (orig, true));
            }
        }
        origin_of_url(&parsed).map(|orig| (orig, false))
    }
}

/// The `scheme://host[:port]` origin of `url`, or `None` when it has no host.
/// `url` strips a scheme-default port while parsing (`https://host:443` parses
/// with `port() == None`), so an explicit default and the implicit form map to
/// the same origin key and a `:443` / `:80` variation cannot fragment the
/// per-origin socket cap; a non-default port (`https://host:8443`) stays
/// distinct, matching undici's per-origin keying.
pub(crate) fn origin_of_url(url: &reqwest::Url) -> Option<String> {
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{}://{host}:{port}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    })
}

/// RAII guard returned from [`ThrottledClient::acquire`]. Holds a
/// semaphore permit alongside a reference to the underlying
/// [`Client`]; the permit is released when the guard is dropped.
///
/// The guard derefs to [`Client`] so callers can chain
/// `guard.get(url).send().await?.json().await?` (or any other
/// reqwest method) directly. **Holding the guard across the body
/// await is the point of the API.** A request's socket FD lives
/// from `connect` all the way through body streaming; dropping the
/// permit when `.send()` returns (right after headers arrive, with
/// the body still pending) means the semaphore stops bounding the
/// real concurrent socket count. Under `try_join_all` fan-out the
/// next batch of permits then `connect()` while previous bodies are
/// still draining, and the per-process FD count overruns the
/// platform limit, surfacing as `EMFILE` "too many open files".
pub struct ThrottledClientGuard<'a> {
    permit: Permit,
    /// The per-origin `maxSockets` permit, held for the same request lifetime
    /// as `permit`. `None` when no `maxSockets` cap is configured or the URL
    /// had no parseable origin.
    host_permit: Option<Permit>,
    /// Counts the request against its origin's timeout cap. `None` when the
    /// URL had no parseable origin.
    origin_permit: Option<OriginPermit>,
    client: &'a Client,
    acquired_at: Instant,
}

/// A response that retains the global and per-origin permits through body reads.
pub struct ThrottledResponse {
    response: reqwest::Response,
    _permit: Permit,
    _host_permit: Option<Permit>,
    _origin_permit: Option<OriginPermit>,
    /// How long [`Self::bytes_stream`] waits for each chunk of the body.
    idle_timeout: Duration,
}

impl ThrottledClientGuard<'_> {
    /// When the guard got its last concurrency permit. Time a request spent
    /// queued for its permits is pnpm's own scheduling, so a measurement of
    /// how long the registry took to answer starts here.
    #[must_use]
    pub fn acquired_at(&self) -> Instant {
        self.acquired_at
    }

    /// Transfer both concurrency permits to the response body owner.
    /// `idle_timeout` bounds each wait for more of the body, not the whole
    /// transfer, so a body that keeps arriving is read to its end.
    #[must_use]
    pub fn retain_for_body(
        self,
        response: reqwest::Response,
        idle_timeout: Duration,
    ) -> ThrottledResponse {
        ThrottledResponse {
            response,
            _permit: self.permit,
            _host_permit: self.host_permit,
            _origin_permit: self.origin_permit,
            idle_timeout,
        }
    }
}

impl ThrottledResponse {
    pub async fn bytes(self) -> Result<bytes::Bytes, reqwest::Error> {
        let Self {
            response,
            _permit,
            _host_permit,
            _origin_permit,
            ..
        } = self;
        response.bytes().await
    }

    /// Buffer at most one channel chunk. The idle timeout and cancellation
    /// remain active even while the consumer stops polling the stream.
    pub fn bytes_stream(
        mut self,
    ) -> impl futures_util::Stream<Item = std::io::Result<bytes::Bytes>> + Send {
        let (sender, receiver) = tokio::sync::mpsc::channel(1);
        let (completion_sender, completion) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let result = tokio::select! {
                () = sender.closed() => Ok(()),
                result = self.forward_body(&sender) => result,
            };
            drop(self);
            let _ = completion_sender.send(result);
        });
        futures_util::stream::try_unfold(
            (receiver, completion),
            |(mut receiver, completion)| async move {
                if let Some(chunk) = receiver.recv().await {
                    return Ok(Some((chunk, (receiver, completion))));
                }
                completion.await.map_err(std::io::Error::other)??;
                Ok::<_, std::io::Error>(None)
            },
        )
    }
}

impl ThrottledResponse {
    /// Send each chunk of the body to `sender`. Fails when the next chunk
    /// takes longer than the idle timeout to arrive, or the reader takes
    /// longer than it to accept one, so a stalled reader releases the
    /// permits too.
    async fn forward_body(
        &mut self,
        sender: &tokio::sync::mpsc::Sender<bytes::Bytes>,
    ) -> std::io::Result<()> {
        let stalled = |what: &str| {
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("{what} stalled past the timeout"),
            )
        };
        loop {
            let chunk = tokio::time::timeout(self.idle_timeout, self.response.chunk())
                .await
                .map_err(|_| stalled("the upstream response body"))?
                .map_err(std::io::Error::other)?;
            let Some(chunk) = chunk else { return Ok(()) };
            match tokio::time::timeout(self.idle_timeout, sender.send(chunk)).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return Ok(()),
                Err(_) => return Err(stalled("the reader of the response body")),
            }
        }
    }
}

impl Deref for ThrottledResponse {
    type Target = reqwest::Response;

    fn deref(&self) -> &Self::Target {
        &self.response
    }
}

impl std::fmt::Debug for ThrottledResponse {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ThrottledResponse")
            .field("response", &self.response)
            .field("idle_timeout", &self.idle_timeout)
            .finish_non_exhaustive()
    }
}

impl Deref for ThrottledClientGuard<'_> {
    type Target = Client;

    fn deref(&self) -> &Client {
        self.client
    }
}

impl ThrottledClient {
    /// Replace the sink for warnings about requests and the metadata they
    /// return.
    #[expect(
        clippy::missing_panics_doc,
        reason = "the handler lock is held only to copy or replace a `fn` pointer"
    )]
    pub fn set_warning_handler(&self, handler: fn(&str)) {
        *self.warning_handler.write().expect("warning-handler lock poisoned") = handler;
    }

    /// Emit a warning through the configured sink.
    pub fn warn(&self, message: &str) {
        self.warning_handler()(message);
    }

    /// The configured warning sink, for callers that warn without holding
    /// the client.
    #[expect(
        clippy::missing_panics_doc,
        reason = "the handler lock is held only to copy or replace a `fn` pointer"
    )]
    pub fn warning_handler(&self) -> fn(&str) {
        *self.warning_handler.read().expect("warning-handler lock poisoned")
    }

    /// The `fetchWarnTimeoutMs` threshold configured for this client.
    pub fn fetch_warn_timeout(&self) -> Duration {
        self.fetch_warn_timeout
    }

    /// The `fetchMinSpeedKiBps` threshold configured for this client.
    pub fn fetch_min_speed_ki_bps(&self) -> u64 {
        self.fetch_min_speed_ki_bps
    }

    /// Acquire a permit and return a guard granting access to the
    /// underlying [`Client`].
    pub async fn acquire(&self) -> ThrottledClientGuard<'_> {
        let permit = self.semaphore.acquire(UNPRIORITIZED).await;
        ThrottledClientGuard {
            permit,
            host_permit: None,
            origin_permit: None,
            client: self.default_clients.default_client(),
            acquired_at: Instant::now(),
        }
    }

    /// Install a per-origin socket cap (the `maxSockets` setting) on this
    /// client. Absent configuration (`None`) leaves direct origins uncapped
    /// while capping proxied origins at [`DEFAULT_MAX_SOCKETS`]. An explicit
    /// `Some(0)` leaves all origins uncapped. `Some(n)` applies `n` as the
    /// socket limit across all origins. Chained onto [`Self::for_installs`]
    /// at the install call sites; the client's other constructors leave it
    /// uncapped.
    #[must_use]
    pub fn with_max_sockets_per_host(mut self, max_sockets: Option<usize>) -> Self {
        self.origin_limits.sockets = HostSocketLimit::new(max_sockets);
        self
    }

    /// Acquire a permit and return a guard granting access to the
    /// per-registry [`Client`] that matches `url`'s nerf-darted form
    /// (falling back to the default client when no override matches).
    ///
    /// Takes `url` as `&str` so callers don't have to round-trip
    /// `format!("{registry}{name}")` strings through `Url::parse`
    /// just to satisfy the type signature, the lookup itself works
    /// on the raw string form.
    pub async fn acquire_for_url(&self, url: &str) -> reqwest::Result<ThrottledClientGuard<'_>> {
        self.acquire_for_url_with_priority(url, UNPRIORITIZED).await
    }

    /// [`Self::acquire_for_url`], but queueing behind the saturated
    /// pool at an explicit `priority` instead of [`UNPRIORITIZED`].
    /// [`BACKGROUND`] selects the background class (bulk verification
    /// metadata); any other value selects the throughput class.
    pub async fn acquire_for_url_with_priority(
        &self,
        url: &str,
        priority: u64,
    ) -> reqwest::Result<ThrottledClientGuard<'_>> {
        self.acquire_with_client(
            url,
            priority,
            ClientVariant { forbid_redirects: false, decode_content: true },
        )
        .await
    }

    /// [`Self::acquire_for_url_with_priority`] using a client that returns the
    /// first redirect response instead of following it.
    pub async fn acquire_for_url_without_redirects_with_priority(
        &self,
        url: &str,
        priority: u64,
    ) -> reqwest::Result<ThrottledClientGuard<'_>> {
        self.acquire_with_client(
            url,
            priority,
            ClientVariant { forbid_redirects: true, decode_content: true },
        )
        .await
    }

    /// [`Self::acquire_for_url_with_priority`] for an archive download. The
    /// client sends no `Accept-Encoding` and leaves the response's
    /// `Content-Encoding` in place, so the caller negotiates and decodes the
    /// content coding itself.
    pub async fn acquire_archive_for_url_with_priority(
        &self,
        url: &str,
        priority: u64,
        follow_redirects: bool,
    ) -> reqwest::Result<ThrottledClientGuard<'_>> {
        self.acquire_with_client(
            url,
            priority,
            ClientVariant { forbid_redirects: !follow_redirects, decode_content: false },
        )
        .await
    }
}

pub struct SecureAuthResponse {
    pub status: reqwest::StatusCode,
    pub body: Vec<u8>,
    pub body_truncated: bool,
    pub url: String,
}

fn ignore_warning(_: &str) {}

impl<Inner> CappedDnsResolver<Inner> {
    fn new(inner: Inner, concurrency: NonZeroUsize) -> Self {
        Self { inner: Arc::new(inner), permits: Arc::new(Semaphore::new(concurrency.get())) }
    }
}

impl<Inner> Resolve for CappedDnsResolver<Inner>
where
    Inner: Resolve + 'static,
{
    #[cfg(target_family = "wasm")]
    fn uses_host_resolution(&self) -> bool {
        self.inner.uses_host_resolution()
    }

    fn resolve(&self, name: Name) -> Resolving {
        let inner = Arc::clone(&self.inner);
        let permits = Arc::clone(&self.permits);
        Box::pin(async move {
            let _permit =
                permits.acquire_owned().await.expect("DNS concurrency semaphore is never closed");
            inner.resolve(name).await
        })
    }
}

/// Error surface of [`ThrottledClient::for_installs`]. Wraps either a
/// proxy URL failure or a TLS material failure, the caller gets one
/// error type to handle regardless of which side of `for_installs`
/// rejected the input.
#[derive(Debug, derive_more::Display, derive_more::Error, miette::Diagnostic)]
#[non_exhaustive]
pub enum ForInstallsError {
    #[diagnostic(transparent)]
    Proxy(#[error(source)] ProxyError),

    #[diagnostic(transparent)]
    Tls(#[error(source)] TlsError),

    /// `network_concurrency` resolved to `0`. A zero-permit semaphore
    /// would make every `acquire` block forever, hanging the install.
    /// pnpm rejects the same value (its `p-queue` throws
    /// `Expected concurrency to be a number from 1 and up`) so pacquet
    /// fails fast rather than deadlock.
    #[display("networkConcurrency must be at least 1")]
    ZeroNetworkConcurrency,
}

impl From<ProxyError> for ForInstallsError {
    fn from(value: ProxyError) -> Self {
        ForInstallsError::Proxy(value)
    }
}

impl From<TlsError> for ForInstallsError {
    fn from(value: TlsError) -> Self {
        ForInstallsError::Tls(value)
    }
}

/// This is only necessary for tests.
impl Default for ThrottledClient {
    fn default() -> Self {
        ThrottledClient::new_for_installs()
    }
}

mod certificates;
#[cfg(target_vendor = "apple")]
use certificates::is_platform_verifier_available;
use certificates::{
    AppliedTls,
    TrustRoots,
    apply_tls,
    load_node_extra_ca_certs,
    merge_tls,
};

mod client_set;
use client_set::{
    ClientPair,
    ClientSet,
    OwnedClientInputs,
};

mod client_builder;
use client_builder::{
    CappedDnsResolver,
    ClientBuildInputs,
    ClientVariant,
    build_client_with_root_fallback,
    configured_proxy,
    is_redirect_status,
};
use redirect_guard::MAX_REDIRECT_HOPS;

mod requests;

mod initialization;
