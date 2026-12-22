use super::{
    DEFAULT_USER_AGENT,
    ForInstallsError,
    NetworkSettings,
    RedirectGuard,
    TlsConfig,
    TlsError,
    bundled_root_certs,
    certificates::{
        AppliedTls,
        TrustRoots,
        apply_tls,
    },
    proxy::{
        NoProxyMatcher,
        parse_proxy_url,
        strip_userinfo,
    },
};
use crate::redirect_guard::{
    BlockedRedirect,
    MAX_REDIRECT_HOPS,
};
#[cfg(not(target_family = "wasm"))]
use reqwest::dns::Addrs;
use reqwest::{
    Client,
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
    num::NonZeroUsize,
    sync::{
        Arc,
        LazyLock,
    },
    time::Duration,
};
use tokio::sync::Semaphore;

/// Everything a client build shares across the per-registry variants.
///
/// Both `new_for_installs` and [`ThrottledClient::for_installs`](crate::ThrottledClient::for_installs)
/// route through this helper so a single source of truth governs
/// timeouts, HTTP-version, resolver, and the User-Agent header.
///
/// `settings.fetch_timeout` drives both the read timeout and the
/// connect timeout, bounding how long a request may make no progress.
/// `settings.user_agent` is sent verbatim; a value that cannot be
/// encoded as an HTTP header falls back to [`DEFAULT_USER_AGENT`].
#[derive(Clone)]
pub(super) struct ClientBuildInputs<'a> {
    pub(super) settings: &'a NetworkSettings,
    pub(super) https: Option<reqwest::Url>,
    pub(super) http: Option<reqwest::Url>,
    pub(super) no_proxy: Arc<NoProxyMatcher>,
    pub(super) extra_ca_certs: Vec<reqwest::Certificate>,
    pub(super) redirect_guard: Option<&'a RedirectGuard>,
    pub(super) redirect_tls: Option<RedirectGuard>,
    pub(super) dns_resolver: Arc<dyn Resolve>,
}

/// The behaviors in which the clients of one [`ThrottledClient`](crate::ThrottledClient)
/// differ; everything else comes from [`ClientBuildInputs`].
#[derive(Clone, Copy)]
pub(super) struct ClientVariant {
    pub(super) forbid_redirects: bool,
    /// Whether reqwest removes the response's `Content-Encoding` itself. Archive
    /// clients leave it to the fetcher, which bounds the zstd window.
    pub(super) decode_content: bool,
}

/// Build one client, falling back to the bundled roots when the platform
/// trust store cannot be loaded or when the platform verifier is unavailable.
pub(super) fn build_client_with_root_fallback(
    inputs: &ClientBuildInputs<'_>,
    effective_tls: &TlsConfig,
    variant: ClientVariant,
) -> Result<Client, TlsError> {
    #[cfg(target_vendor = "apple")]
    let platform_supported = super::certificates::is_platform_verifier_available();
    #[cfg(not(target_vendor = "apple"))]
    let platform_supported = true;

    if platform_supported {
        let platform = match build_platform_client(inputs, effective_tls, variant)? {
            Ok(client) => return Ok(client),
            Err(platform) => platform,
        };
        client_builder(inputs, effective_tls, TrustRoots::Bundled, variant)?
            .build()
            .map_err(|bundled| TlsError::ClientBuild { platform, bundled })
    } else {
        let bundled = client_builder(inputs, effective_tls, TrustRoots::Bundled, variant)?.build();
        match bundled {
            Ok(client) => Ok(client),
            Err(bundled) => {
                let platform =
                    client_builder(inputs, effective_tls, TrustRoots::Platform, variant)?
                        .build()
                        .err()
                        .unwrap_or_else(|| {
                            reqwest::Client::builder()
                                .tls_danger_accept_invalid_hostnames(true)
                                .build()
                                .unwrap_err()
                        });
                Err(TlsError::ClientBuild { platform, bundled })
            }
        }
    }
}

/// Build one client on the platform trust store. Extra roots alone keep the
/// platform verifier constructible, so an empty system trust store only fails
/// a build that leaves them out.
pub(super) fn build_platform_client(
    inputs: &ClientBuildInputs<'_>,
    effective_tls: &TlsConfig,
    variant: ClientVariant,
) -> Result<reqwest::Result<Client>, TlsError> {
    if !inputs.extra_ca_certs.is_empty() {
        let system_only = ClientBuildInputs { extra_ca_certs: Vec::new(), ..inputs.clone() };
        if let Err(error) =
            client_builder(&system_only, effective_tls, TrustRoots::Platform, variant)?.build()
        {
            return Ok(Err(error));
        }
    }
    Ok(client_builder(inputs, effective_tls, TrustRoots::Platform, variant)?.build())
}

/// The builder for one client: proxies, additive roots, TLS, and the redirect
/// policy.
fn client_builder(
    inputs: &ClientBuildInputs<'_>,
    effective_tls: &TlsConfig,
    trust_roots: TrustRoots,
    variant: ClientVariant,
) -> Result<reqwest::ClientBuilder, TlsError> {
    // `no_proxy` also stops reqwest from reading the proxy environment
    // variables itself. `ProxyConfig` has already resolved them, and a
    // resolved "no proxy", such as `proxy=false`, must stay that way.
    let mut builder = default_client_builder(inputs.settings, variant.decode_content)
        .dns_resolver(Arc::clone(&inputs.dns_resolver))
        .no_proxy();
    if let Some(url) = inputs.https.clone() {
        builder = builder.proxy(build_scheme_proxy(url, "https", Arc::clone(&inputs.no_proxy)));
    }
    if let Some(url) = inputs.http.clone() {
        builder = builder.proxy(build_scheme_proxy(url, "http", Arc::clone(&inputs.no_proxy)));
    }
    // Lowest-priority additive roots; `apply_tls` layers the `.npmrc`
    // ca/cafile roots on top next.
    for cert in &inputs.extra_ca_certs {
        builder = builder.add_root_certificate(cert.clone());
    }
    let AppliedTls { mut builder, has_custom_ca } = apply_tls(builder, effective_tls)?;
    match select_trust_roots(has_custom_ca, trust_roots) {
        EffectiveTrustRoots::CustomOnly => {
            // An explicit, readable `ca` / `cafile` defines the trusted CA set, matching
            // Node's behavior where specifying a custom CA overrides the well-known/system
            // CAs. Verifying with webpki directly also avoids relying on the platform
            // verifier (such as macOS Security.framework / trustd).
            builder = builder.tls_certs_only(std::iter::empty());
        }
        EffectiveTrustRoots::Bundled => {
            // Android's platform verifier requires a JVM, which the standalone CLI does not have.
            builder = builder.tls_certs_only(bundled_root_certs().iter().cloned());
        }
        EffectiveTrustRoots::Platform => {}
    }
    Ok(apply_redirect_policy(builder, inputs, variant.forbid_redirects))
}

/// The trust roots selected for an HTTP client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EffectiveTrustRoots {
    /// Custom CA certificates were provided; system / well-known roots are replaced.
    CustomOnly,
    /// Bundled Mozilla roots are used (either explicitly requested, fallback on Android,
    /// or macOS sandbox fallback).
    Bundled,
    /// Platform trust store is used.
    Platform,
}

/// Decide which trust root set to configure on the client builder based on
/// whether custom CA roots were loaded and the requested fallback policy.
pub(crate) fn select_trust_roots(
    has_custom_ca: bool,
    trust_roots: TrustRoots,
) -> EffectiveTrustRoots {
    if has_custom_ca {
        EffectiveTrustRoots::CustomOnly
    } else if cfg!(target_os = "android") || trust_roots == TrustRoots::Bundled {
        EffectiveTrustRoots::Bundled
    } else {
        EffectiveTrustRoots::Platform
    }
}

/// The proxy URL a setting names, treating an empty value as unset. See the
/// empty-value contract on [`ProxyConfig`](crate::proxy::ProxyConfig).
pub(super) fn configured_proxy(
    raw: Option<&str>,
) -> Result<Option<reqwest::Url>, ForInstallsError> {
    Ok(raw
        .filter(|value| !value.is_empty())
        .map(parse_proxy_url)
        .transpose()?)
}

/// Automatic redirects reuse the same client and therefore require matching TLS settings.
fn apply_redirect_policy(
    builder: reqwest::ClientBuilder,
    inputs: &ClientBuildInputs<'_>,
    forbid_redirects: bool,
) -> reqwest::ClientBuilder {
    let guard = inputs.redirect_guard.cloned();
    let tls = inputs.redirect_tls
        .as_ref()
        .filter(|_| !forbid_redirects)
        .cloned();
    if guard.is_none() && tls.is_none() {
        return if forbid_redirects {
            builder.redirect(reqwest::redirect::Policy::none())
        } else {
            builder
        };
    }
    builder.redirect(guarded_redirect_policy(guard, tls, forbid_redirects))
}

fn guarded_redirect_policy(
    guard: Option<RedirectGuard>,
    tls: Option<RedirectGuard>,
    forbid_redirects: bool,
) -> reqwest::redirect::Policy {
    let default_policy = reqwest::redirect::Policy::default();
    reqwest::redirect::Policy::custom(move |attempt| {
        if guard
            .as_ref()
            .is_some_and(|guard| {
                attempt.previous().len() >= MAX_REDIRECT_HOPS || !guard(attempt.url())
            })
        {
            let target = attempt.url().clone();
            return attempt.error(BlockedRedirect(target));
        }
        if forbid_redirects {
            return attempt.stop();
        }
        if tls
            .as_ref()
            .is_some_and(|allows| !allows(attempt.url()))
        {
            let origin = attempt
                .url()
                .origin()
                .ascii_serialization();
            return attempt.error(format!(
                "Automatic redirect to {origin} requires different registry TLS settings",
            ));
        }
        default_policy.redirect(attempt)
    })
}

pub(super) fn is_redirect_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308)
}

/// Caps concurrent lookups through `Inner`. Clones share the cap.
#[derive(Clone)]
pub(super) struct CappedDnsResolver<Inner> {
    pub(super) inner: Arc<Inner>,
    pub(super) permits: Arc<Semaphore>,
}

#[derive(Clone)]
struct NativeDnsResolver;

impl Resolve for NativeDnsResolver {
    #[cfg(not(target_family = "wasm"))]
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            tokio::net::lookup_host((host, 0)).await
                .map(|addrs| Box::new(addrs) as Addrs)
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)
        })
    }

    #[cfg(target_family = "wasm")]
    fn resolve(&self, _name: Name) -> Resolving {
        Box::pin(async {
            Err(Box::new(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "Direct DNS resolution is unavailable in WebContainers",
            )) as Box<dyn std::error::Error + Send + Sync>)
        })
    }

    #[cfg(target_family = "wasm")]
    fn uses_host_resolution(&self) -> bool {
        true
    }
}

/// Resolve through the platform's `getaddrinfo`, capped at Node's libuv
/// thread-pool width so `mDNSResponder` is not overloaded.
///
/// The system resolver is the only one that sees the whole host
/// configuration, which is why Hickory's pure-Rust resolver is not used
/// on any platform. macOS needs it for the scoped/supplemental resolver
/// graph (VPN split DNS), which Hickory does not read. Windows needs it
/// because Hickory sends every query from a freshly bound wildcard UDP
/// socket, and Windows Defender Firewall treats that bind as a listener:
/// it prompts the user to allow `pnpm.exe`, keyed on the executable's
/// path, so every newly installed engine prompts again
/// (pnpm/pnpm#14405). `getaddrinfo` hands the query to the Dnscache
/// service and binds nothing in this process, and it also honors NRPT and
/// per-adapter DNS settings. Linux needs it because Hickory parses
/// `/etc/resolv.conf` itself and rejects the whole file over one option
/// spelling glibc accepts (`no_tld_query`) or does not know yet, after
/// which reqwest silently falls back to Google's public nameservers
/// (pnpm/pnpm#14469). `getaddrinfo` also consults `nsswitch.conf`
/// sources such as `nss-resolve` and `nss-mdns` that Hickory bypasses.
#[must_use]
pub fn native_dns_resolver() -> Arc<dyn Resolve> {
    static RESOLVER: LazyLock<Arc<CappedDnsResolver<NativeDnsResolver>>> = LazyLock::new(|| {
        const DNS_CONCURRENCY: NonZeroUsize = NonZeroUsize::new(4).expect("four is non-zero");
        Arc::new(CappedDnsResolver::new(NativeDnsResolver, DNS_CONCURRENCY))
    });
    Arc::clone(&RESOLVER) as Arc<dyn Resolve>
}

fn default_client_builder(
    settings: &NetworkSettings,
    decode_content: bool,
) -> reqwest::ClientBuilder {
    let user_agent = HeaderValue::from_str(&settings.user_agent)
        .unwrap_or_else(|_| HeaderValue::from_static(DEFAULT_USER_AGENT));
    let mut default_headers = HeaderMap::with_capacity(1);
    default_headers.insert(USER_AGENT, user_agent);
    Client::builder()
        .http1_only()
        // Metadata clients let reqwest remove the content coding; archive
        // clients leave it to the fetcher, which bounds the zstd window.
        .gzip(decode_content)
        .zstd(decode_content)
        .default_headers(default_headers)
        .connect_timeout(settings.fetch_timeout)
        .read_timeout(settings.fetch_timeout)
        .pool_idle_timeout(Duration::from_secs(4))
        .pool_max_idle_per_host(super::DEFAULT_MAX_SOCKETS)
        .tcp_keepalive(Some(Duration::from_secs(15)))
}

/// Build a [`Proxy`] that routes only requests whose target scheme matches
/// `scheme` ("http" or "https") and whose host doesn't fall under the
/// no-proxy bypass. Userinfo is stripped from the URL and re-attached
/// via [`Proxy::basic_auth`] after percent-decoding so usernames /
/// passwords with `%XX` escapes (e.g. `@` in a password) reach the
/// upstream proxy decoded.
fn build_scheme_proxy(
    url: reqwest::Url,
    scheme: &'static str,
    no_proxy: Arc<NoProxyMatcher>,
) -> Proxy {
    let (clean_url, auth) = strip_userinfo(url);
    let mut proxy = Proxy::custom(move |target| {
        if no_proxy.matches_url(target) {
            return None;
        }
        (target.scheme() == scheme).then(|| clean_url.clone())
    });
    if let Some((user, pass)) = auth {
        proxy = proxy.basic_auth(&user, &pass);
    }
    proxy
}

/// Default number of concurrent in-flight network requests.
///
/// The `networkConcurrency` formula:
///
/// ```text
/// networkConcurrency = min(96, max(maxWorkers * 3, 64))
/// // maxWorkers = max(1, availableParallelism() - 1)
/// ```
///
/// Concretely: 64 up to a 22-core machine, scaling with cores beyond
/// that, capped at 96. The floor matters more than the scaling:
/// downloads are I/O-bound, not CPU-bound, and a low-latency registry
/// only saturates when enough requests are in flight, a CPU-derived
/// floor left 4-core CI runners draining 600-tarball installs 16 at a
/// time, several times slower than the same network could serve.
///
/// Uses [`std::thread::available_parallelism`] rather than
/// `num_cpus::get()` so cgroup / CPU-quota limits in containers and
/// CI runners are respected, `num_cpus` reports the host's logical
/// CPU count, which on a quota-limited runner can over-report and
/// push effective concurrency past what the kernel will actually
/// schedule (matching the convention `crates/cli` already uses for
/// rayon pool sizing, see `crates/cli/src/lib.rs`).
pub fn default_network_concurrency() -> usize {
    let available_parallelism = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let max_workers = available_parallelism.saturating_sub(1).max(1);
    max_workers.saturating_mul(3).clamp(64, 96)
}
