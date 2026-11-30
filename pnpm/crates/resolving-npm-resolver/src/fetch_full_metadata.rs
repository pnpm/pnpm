//! No-cache metadata fetcher.
//!
//! Issues a GET against `<registry>/<package>`. The `full_metadata`
//! flag picks between the **full** packument
//! (`Accept: application/json; q=1.0, */*`) and the **abbreviated**
//! install-v1 form
//! (`Accept: application/vnd.npm.install-v1+json; q=1.0,
//! application/json; q=0.8, */*`). The two forms are byte-different:
//! the abbreviated document drops the per-version `time` map,
//! `_npmUser`, and `dist.attestations`, which are exactly the fields
//! the `minimumReleaseAge` and `trustPolicy='no-downgrade'` checks
//! read.
//!
//! Callers that need maturity / trust evidence (the verifier and the
//! resolver's upgrade-on-recent-modified path) must request full
//! metadata. The resolver's default install path requests
//! abbreviated and upgrades to full only when the maturity check
//! demands it.

use pnpm_network::{
    AuthHeaders,
    PackageRequest,
    RetryOpts,
    ThrottledClient,
    ThrottledClientGuard,
    read_self_delimiting_body,
    redact_url_credentials,
    redact_url_for_display,
    retry_async,
};
use pnpm_registry::Package;
use reqwest::{
    Response,
    StatusCode,
    header,
};
use serde::{
    Deserialize,
    de::IgnoredAny,
};
use std::time::Duration;

use crate::{
    FetchMetadataError,
    decode_pool::run_decode,
    metadata_cache_policy::{
        DocumentKind,
        normalizes_to_abbreviated,
    },
    mirror::clear_meta,
    pick_package_from_meta::has_unpublished_versions,
    registry_url::to_registry_url,
};

/// Accept header for the full packument.
pub(crate) const ACCEPT_FULL_DOC: &str = "application/json; q=1.0, */*";

/// Accept header for the abbreviated `install-v1` packument.
pub(crate) const ACCEPT_ABBREVIATED_DOC: &str =
    "application/vnd.npm.install-v1+json; q=1.0, application/json; q=0.8, */*";

/// Accept header for pnpr's own package document, sent only to a registry
/// declared `serverType: pnpr`.
pub(crate) const ACCEPT_PNPR_DOC: &str = "application/vnd.pnpr.install-v2+json; q=1.0, \
     application/vnd.npm.install-v1+json; q=0.9, application/json; q=0.8, */*";

/// Content type of pnpr's own package document, which may leave a version's
/// manifest in its release record.
const INSTALL_V2_CONTENT_TYPE: &str = "application/vnd.pnpr.install-v2+json";

/// The response header with which pnpr identifies its package documents.
const PNPR_REGISTRY_HEADER: &str = "pnpr-registry";

/// Content type of an abbreviated (install-oriented) packument. A
/// spec-compliant registry echoes this in the response `Content-Type` when it
/// honors the abbreviated `Accept` header. Its absence signals that the
/// registry ignored the header and served the full document instead.
/// <https://github.com/npm/registry/blob/ae49abf1ba/docs/responses/package-metadata.md>
const ABBREVIATED_META_CONTENT_TYPE: &str = "application/vnd.npm.install-v1+json";

/// `true` when `Cache-Control` says the metadata document is already stale.
///
/// `max-age=0`, `no-cache`, and `no-store` are the signals a registry uses
/// when a later publish must not be hidden behind the previous document.
/// A positive `max-age` stays cacheable and keeps conditional requests.
pub(crate) fn metadata_response_is_uncacheable(headers: &header::HeaderMap) -> bool {
    // `get` returns only the first field. A registry can send
    // `Cache-Control: public` and `Cache-Control: no-cache` as two
    // fields; any one of them forbidding reuse wins.
    headers
        .get_all(header::CACHE_CONTROL)
        .iter()
        .map(reqwest::header::HeaderValue::to_str)
        .filter_map(Result::ok)
        .any(cache_control_value_is_uncacheable)
}

fn cache_control_value_is_uncacheable(value: &str) -> bool {
    value
        .split(',')
        .any(|directive| {
            let directive = directive.trim();
            if directive.eq_ignore_ascii_case("no-cache")
                || directive.eq_ignore_ascii_case("no-store")
            {
                return true;
            }
            let Some((name, age)) = directive.split_once('=') else {
                return false;
            };
            name.trim().eq_ignore_ascii_case("max-age") && age.trim().parse::<u64>().ok() == Some(0)
        })
}

/// Whether the response `Content-Type` declares the abbreviated packument
/// media type. Parameters (`; charset=utf-8`) are dropped and the comparison
/// is case-insensitive (RFC 9110 §8.3.1).
pub(crate) fn is_abbreviated_content_type(headers: &header::HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .map(reqwest::header::HeaderValue::to_str)
        .and_then(Result::ok)
        .is_some_and(|value| {
            let media_type = value.split_once(';').map_or(value, |(media_type, _)| media_type);
            let media_type = media_type.trim();
            media_type.eq_ignore_ascii_case(ABBREVIATED_META_CONTENT_TYPE)
                || media_type.eq_ignore_ascii_case(INSTALL_V2_CONTENT_TYPE)
        })
}

/// A metadata body, in npm's format or, when `install_v2`, in pnpr's own.
fn parse_metadata(body: &str, install_v2: bool) -> serde_json::Result<Package> {
    if install_v2 { pnpm_registry::parse_install_v2(body) } else { serde_json::from_str(body) }
}

/// [`parse_metadata`], with a body that fails to parse reported as
/// [`FetchMetadataError::Unpublished`] when it is npm's record of a fully
/// unpublished package, and as [`FetchMetadataError::Decode`] otherwise.
fn decode_metadata(body: &str, install_v2: bool, url: &str) -> Result<Package, FetchMetadataError> {
    parse_metadata(body, install_v2)
        .map_err(|error| {
            let url = redact_url_credentials(url);
            if !install_v2 && is_unpublished_packument(body) {
                FetchMetadataError::Unpublished { url }
            } else {
                FetchMetadataError::Decode { url, error }
            }
        })
}

/// Whether `body` is npm's record of a fully unpublished package: a
/// non-empty `time.unpublished.versions` and neither `dist-tags` nor
/// `versions`.
fn is_unpublished_packument(body: &str) -> bool {
    // Runs only after the body failed to parse as a `Package`, so it skips
    // every field but the marker instead of building the whole document again.
    #[derive(Deserialize)]
    struct Packument {
        #[serde(rename = "dist-tags")]
        dist_tags: Option<IgnoredAny>,
        versions: Option<IgnoredAny>,
        time: Option<Time>,
    }
    #[derive(Deserialize)]
    struct Time {
        unpublished: Option<serde_json::Value>,
    }
    let Ok(packument) = serde_json::from_str::<Packument>(body) else { return false };
    packument.dist_tags.is_none()
        && packument.versions.is_none()
        && packument.time
            .and_then(|time| time.unpublished)
            .is_some_and(|marker| has_unpublished_versions(&marker))
}

/// Whether the response is pnpr's own package document.
fn is_install_v2_content_type(headers: &header::HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .map(reqwest::header::HeaderValue::to_str)
        .and_then(Result::ok)
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .is_some_and(|trimmed| trimmed.eq_ignore_ascii_case(INSTALL_V2_CONTENT_TYPE))
}

/// Warn, once per registry, that `registry` sent a package document with
/// [`PNPR_REGISTRY_HEADER`] although it is not declared `serverType: pnpr`:
/// the install works from npm's documents, without what only pnpr's carry.
fn warn_about_undeclared_pnpr(http_client: &ThrottledClient, registry: &str) {
    static WARNED: std::sync::LazyLock<std::sync::Mutex<indexmap::IndexSet<String>>> =
        std::sync::LazyLock::new(Default::default);
    if !crate::warn_once::first_warning(&WARNED, registry.to_string(), 64) {
        return;
    }
    http_client.warn(&format!(
        r#"The registry {} is a pnpr registry. Declare it with "serverType: pnpr" under "registries" in pnpm-workspace.yaml to install its revisions and the facts it records about each package's archives."#,
        redact_url_for_display(registry),
    ));
}

/// Options bundle for [`fetch_full_metadata`]. The cached variant
/// ([`crate::FetchFullMetadataCachedOptions`]) layers a
/// cache-directory field on top of these.
#[derive(Debug, Clone)]
pub struct FetchFullMetadataOptions<'a> {
    pub registry: &'a str,
    /// `true` requests the full packument (with `time`, `_npmUser`,
    /// and `dist.attestations`); `false` requests the abbreviated
    /// `install-v1` form.
    pub full_metadata: bool,
    /// Optional `If-None-Match` header value. When `Some`, the
    /// registry can answer the request with `304 Not Modified` and
    /// the fetcher returns [`FetchFullMetadataOutcome::NotModified`]
    /// instead of a body.
    pub etag: Option<&'a str>,
    /// Optional `If-Modified-Since` header value. Same role as
    /// [`Self::etag`], gives the registry a chance to short-circuit
    /// the body re-download.
    pub modified: Option<&'a str>,
    pub http: crate::MetadataHttpClient<'a>,
}

/// Outcome of a [`fetch_full_metadata`] call. The caller reacts
/// differently to a 304 than to a 200. [`Package`] is boxed so the
/// size of the enum stays small even though a full packument can be
/// many KB.
#[derive(Debug, Clone)]
pub enum FetchFullMetadataOutcome {
    /// Registry returned a 2xx with a parsed body.
    Modified(Box<Package>),
    /// Registry returned `304 Not Modified` because the conditional
    /// headers matched. Callers keep the meta they already have.
    NotModified,
}

pub(crate) struct MetadataRequestOptions<'a> {
    pub pkg_name: &'a str,
    pub url: &'a str,
    pub accept: &'a str,
    /// Network-permit class of the request:
    /// [`pnpm_network::UNPRIORITIZED`] for fetches that gate
    /// resolution progress, [`pnpm_network::BACKGROUND`] for the
    /// lockfile-verification fan-out.
    pub priority: u64,
    pub etag: Option<&'a str>,
    pub modified: Option<&'a str>,
    /// Send `Cache-Control: no-cache`, so an intermediary cannot answer from
    /// its own copy without asking the origin. With [`Self::etag`] or
    /// [`Self::modified`] the origin still answers a current mirror with a
    /// `304`. Without them only a body can satisfy the request.
    pub bypass_cache: bool,
    pub http: crate::MetadataHttpClient<'a>,
}

#[derive(Debug, Clone, Copy)]
pub struct MetadataHttpClient<'a> {
    pub http_client: &'a ThrottledClient,
    pub auth_headers: &'a AuthHeaders,
    pub retry_opts: RetryOpts,
}

impl MetadataHttpClient<'_> {
    /// One HTTP attempt. [`crate::FetchMetadataError::is_transient`]
    /// owns the caller's retry budget around the whole fetch, so the
    /// inner send must not spend it again.
    pub(crate) fn one_attempt(self) -> Self {
        Self { retry_opts: RetryOpts { retries: 0, ..self.retry_opts }, ..self }
    }
}

/// Send a metadata GET, retrying an unsolicited 304 once with intermediary
/// cache reuse disabled. A repeated 304 cannot validate any local body and is
/// reported with the same error in both pnpm implementations.
///
/// A validator-free [`MetadataRequestOptions::bypass_cache`] request already
/// disabled intermediary reuse, so that retry would only repeat itself: its
/// 304 fails straight away instead.
///
/// A 304 to a revalidation sent without `bypass_cache` whose `Cache-Control`
/// forbids reuse (see [`metadata_response_is_uncacheable`]) is asked once
/// more without validators. Only a mirror without the uncacheable flag sends
/// such a revalidation, and a stale intermediary can answer it with a 304. If
/// the validator-free request is answered with a 304 too, it is returned as
/// is and the caller serves its mirror.
pub(crate) async fn send_metadata_request<'a>(
    opts: &MetadataRequestOptions<'a>,
) -> Result<(ThrottledClientGuard<'a>, Response), FetchMetadataError> {
    // The route policy decides whether this origin may be reached at all,
    // here rather than when the request that named it was read: a registry a
    // caller configures but never resolves from costs nothing.
    if !opts.http.auth_headers.allows_fetch(opts.url) {
        return Err(FetchMetadataError::OffAllowlist { url: redact_url_credentials(opts.url) });
    }
    let validators = Validators::for_request(opts);
    let (client, response) = send_once(opts, &validators, opts.bypass_cache).await?;
    if response.status() != StatusCode::NOT_MODIFIED {
        return Ok((client, response));
    }
    if validators.any() {
        if opts.bypass_cache || !metadata_response_is_uncacheable(response.headers()) {
            return Ok((client, response));
        }
        drop(client);
        return send_once(opts, &Validators::NONE, true).await;
    }
    drop(client);
    if opts.bypass_cache {
        return Err(FetchMetadataError::NotModifiedWithoutCache {
            pkg_name: opts.pkg_name.to_string(),
        });
    }

    let (client, response) = send_once(opts, &validators, true).await?;
    if response.status() == StatusCode::NOT_MODIFIED {
        drop(client);
        return Err(FetchMetadataError::NotModifiedWithoutCache {
            pkg_name: opts.pkg_name.to_string(),
        });
    }
    Ok((client, response))
}

/// The conditional-request headers this call may send.
struct Validators<'a> {
    etag: Option<&'a str>,
    modified: Option<String>,
}

impl<'a> Validators<'a> {
    const NONE: Validators<'static> = Validators { etag: None, modified: None };

    fn for_request(opts: &MetadataRequestOptions<'a>) -> Self {
        Validators {
            etag: opts.etag.filter(|value| !value.is_empty()),
            modified: opts.modified
                .filter(|value| !value.is_empty())
                .and_then(to_http_date),
        }
    }

    fn any(&self) -> bool {
        self.etag.is_some() || self.modified.is_some()
    }
}

async fn send_once<'a>(
    opts: &MetadataRequestOptions<'a>,
    validators: &Validators<'_>,
    bypass_cache: bool,
) -> Result<(ThrottledClientGuard<'a>, Response), FetchMetadataError> {
    let headers = metadata_headers(opts.accept, validators, bypass_cache);
    if let Some(response) =
        opts.http.auth_headers.fetch_local(opts.url, Some(opts.pkg_name), headers)
    {
        let guard = opts.http.http_client
            .acquire_for_url_with_priority(opts.url, opts.priority)
            .await
            .map_err(|error| FetchMetadataError::Network {
                url: redact_url_for_display(opts.url),
                error: pnpm_network::redact_request_error(error),
            })?;
        return Ok((guard, response.await));
    }
    send_remote_once(opts, validators, bypass_cache).await
}

async fn send_remote_once<'a>(
    opts: &MetadataRequestOptions<'a>,
    validators: &Validators<'_>,
    bypass_cache: bool,
) -> Result<(ThrottledClientGuard<'a>, Response), FetchMetadataError> {
    PackageRequest {
        url: opts.url,
        package: opts.pkg_name,
        auth: opts.http.auth_headers,
        headers: metadata_headers(opts.accept, validators, bypass_cache),
        method: reqwest::Method::GET,
        priority: opts.priority,
    }
    .send(opts.http.http_client, opts.http.retry_opts)
    .await
    .map_err(|error| FetchMetadataError::Network {
        url: redact_url_for_display(opts.url),
        error: pnpm_network::redact_request_error(error),
    })
}

fn metadata_headers(
    accept: &str,
    validators: &Validators<'_>,
    bypass_cache: bool,
) -> header::HeaderMap {
    let mut headers = header::HeaderMap::new();
    headers.insert(header::ACCEPT, accept.parse().expect("static accept header"));
    for (name, value) in [
        (header::IF_NONE_MATCH, validators.etag),
        (header::IF_MODIFIED_SINCE, validators.modified.as_deref()),
    ] {
        if let Some(value) = value.map(str::parse).and_then(Result::ok) {
            headers.insert(name, value);
        }
    }
    if bypass_cache {
        headers.insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-cache"));
    }
    headers
}

/// Convert a stored `modified` value (the packument's ISO-8601
/// `time.modified`) to the HTTP-date form `If-Modified-Since` requires
/// (RFC 9110 §8.8.3), the same conversion the TypeScript CLI applies with
/// `toUTCString()`. A date without a time is midnight UTC, as JavaScript's
/// `Date` reads it. A value already in HTTP-date form is kept. `None` when
/// the value parses as none of these, or names a time outside the years
/// 1970 to 9999 that an HTTP date can carry, so it is dropped instead of
/// sent, a recipient must ignore a malformed `If-Modified-Since` anyway.
fn to_http_date(value: &str) -> Option<String> {
    let time: jiff::Timestamp = if let Ok(datetime) = pnpm_time::parse_rfc3339(value) {
        datetime
    } else if let Ok(date) = jiff::civil::Date::strptime("%Y-%m-%d", value) {
        date.at(0, 0, 0, 0)
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .ok()?
            .timestamp()
    } else {
        return httpdate::parse_http_date(value).ok().map(httpdate::fmt_http_date);
    };
    // `fmt_http_date` panics outside that range.
    if time < jiff::Timestamp::UNIX_EPOCH {
        return None;
    }
    std::time::SystemTime::try_from(time).ok().map(httpdate::fmt_http_date)
}

/// Fetch the registry metadata document for `pkg_name`. The
/// `full_metadata` flag on [`FetchFullMetadataOptions`] picks
/// between the full and abbreviated packument forms.
pub async fn fetch_full_metadata(
    pkg_name: &str,
    opts: &FetchFullMetadataOptions<'_>,
) -> Result<FetchFullMetadataOutcome, FetchMetadataError> {
    let url = to_registry_url(opts.registry, pkg_name);
    let kind = DocumentKind::requested(opts.full_metadata);
    retry_async(&url, opts.http.retry_opts, FetchMetadataError::is_transient, || {
        one_metadata_attempt(pkg_name, opts, &url, kind)
    })
    .await
}

async fn one_metadata_attempt(
    pkg_name: &str,
    opts: &FetchFullMetadataOptions<'_>,
    url: &str,
    kind: DocumentKind,
) -> Result<FetchFullMetadataOutcome, FetchMetadataError> {
    let (client, response) = send_metadata_request(&MetadataRequestOptions {
        pkg_name,
        url,
        accept: kind.accept(false),
        priority: pnpm_network::UNPRIORITIZED,
        etag: opts.etag,
        modified: opts.modified,
        bypass_cache: false,
        http: opts.http.one_attempt(),
    })
    .await?;
    if response.status() == StatusCode::NOT_MODIFIED {
        return Ok(FetchFullMetadataOutcome::NotModified);
    }
    let normalize = normalizes_to_abbreviated(kind, response.headers());
    let meta = decode_metadata_response(
        MetadataResponse {
            client,
            response,
            url,
            registry: opts.registry,
            asked_install_v2: false,
            http_client: opts.http.http_client,
        },
        normalize,
        Ok,
    )
    .await?;
    Ok(FetchFullMetadataOutcome::Modified(Box::new(meta)))
}

/// A metadata response together with the network permit it holds.
pub(crate) struct MetadataResponse<'a> {
    pub client: ThrottledClientGuard<'a>,
    pub response: Response,
    pub url: &'a str,
    pub registry: &'a str,
    /// Whether the request offered pnpr's own format, so a response in it is
    /// read as one. An unsolicited one is not.
    pub asked_install_v2: bool,
    pub http_client: &'a ThrottledClient,
}

impl MetadataResponse<'_> {
    /// Whether the body is pnpr's own package document: a response in that
    /// format is read as one only when it was asked for. A registry that
    /// identifies itself as pnpr without having been asked gets a warning.
    fn is_install_v2(&self) -> bool {
        let headers = self.response.headers();
        if !self.asked_install_v2 && headers.contains_key(PNPR_REGISTRY_HEADER) {
            warn_about_undeclared_pnpr(self.http_client, self.registry);
        }
        self.asked_install_v2 && is_install_v2_content_type(headers)
    }
}

/// Read a metadata response's body, then parse it and hand it to `finish`
/// off the reactor.
///
/// - A non-`2xx` status fails with [`FetchMetadataError::Network`].
/// - The connection and its network-concurrency permit are released once
///   the body is buffered, before the parse, so the permit bounds sockets,
///   not parses.
/// - `finish` runs on the decode pool too, so it may write the mirror.
/// - The slow-request warning counts from the permit's acquisition to the
///   end of the parse.
pub(crate) async fn decode_metadata_response<Output: Send + 'static>(
    response: MetadataResponse<'_>,
    normalize_to_abbreviated: bool,
    finish: impl FnOnce(Package) -> Result<Output, FetchMetadataError> + Send + 'static,
) -> Result<Output, FetchMetadataError> {
    let install_v2 = response.is_install_v2();
    let MetadataResponse {
        client, response, url, http_client, ..
    } = response;
    let started_at = client.acquired_at();
    let response = response
        .error_for_status()
        .map_err(|error| FetchMetadataError::Network {
            url: redact_url_credentials(url),
            error: error.without_url(),
        })?;
    let raw_body = read_self_delimiting_body(response).await
        .inspect_err(|error| http_client.downscale_on_timeout(url, error))
        .map_err(|error| FetchMetadataError::BodyRead {
            url: redact_url_credentials(url),
            error: error.without_url(),
        })?;
    drop(client);
    // Packuments run to several megabytes for high-release-cadence packages
    // (`@fluentui/*`, `@types/node`, ...); parsing one inline pins a tokio
    // worker for hundreds of milliseconds and stalls every socket that
    // worker pumps.
    let task_url = url.to_string();
    let (output, elapsed) = run_decode(move || {
        let raw_body = raw_body.into_text();
        let mut meta = decode_metadata(&raw_body, install_v2, &task_url)?;
        // Each version's fragment is copied out of the body, so it can go
        // before `finish` writes the mirror.
        drop(raw_body);
        meta.drop_incomplete_publish_times();
        let elapsed = started_at.elapsed();
        if normalize_to_abbreviated {
            meta = normalize_abbreviated_meta(meta);
        }
        Ok::<_, FetchMetadataError>((finish(meta)?, elapsed))
    })
    .await
    .map_err(|error| FetchMetadataError::ParseTask { url: redact_url_credentials(url), error })??;
    warn_if_request_is_slow(http_client, elapsed, url);
    Ok(output)
}

pub(crate) fn warn_if_request_is_slow(http_client: &ThrottledClient, elapsed: Duration, url: &str) {
    let elapsed_ms = elapsed.as_millis();
    if elapsed_ms > http_client.fetch_warn_timeout().as_millis() {
        http_client.warn(&format!("Request took {elapsed_ms}ms: {}", redact_url_for_display(url)));
    }
}

/// Strip a packument served for an **abbreviated** request down to the
/// abbreviated field set, for a registry that ignored the `Accept` header
/// (detected via [`is_abbreviated_content_type`]) and returned the full
/// document. Neither the in-memory pick nor the on-disk mirror then carries
/// the install-irrelevant data (scripts, exports, readme, custom fields) a
/// full document contains. Registries that honor the header (e.g. the npm
/// registry) echo the abbreviated `Content-Type` and skip this entirely.
///
/// Normalization is a cache optimization, not a correctness requirement, so
/// the practically-unreachable [`clear_meta`] failure (a fragment that was
/// parsed from the response body failing to re-parse) keeps the full
/// document rather than failing the fetch.
pub(crate) fn normalize_abbreviated_meta(meta: Package) -> Package {
    match clear_meta(&meta) {
        Ok(normalized) => normalized,
        Err(error) => {
            tracing::warn!(
                target: "pnpm_resolving_npm_resolver",
                %error,
                "could not normalize a non-abbreviated metadata response; keeping the full document",
            );
            meta
        }
    }
}

#[cfg(test)]
mod tests;
