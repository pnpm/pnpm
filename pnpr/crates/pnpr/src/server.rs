pub(crate) mod ecosystem;

pub(crate) use client_ip::{
    ClientIp,
    resolve_client_ip,
};
pub(crate) use grant_directory::validate_for as validate_grant;
pub use lifecycle::{
    prepare_storage,
    serve,
    serve_listener,
    serve_listener_with,
};
pub(crate) use local_registry::LocalRegistry;
pub(crate) use metrics::{
    ResolutionFootprint,
    ServerMetrics,
    TarballRoute,
    serve_metrics,
};
pub(crate) use registry_graph::{
    Credentials,
    DefaultGrants,
    FileReferences,
    HostedChange,
    RoutingSnapshot,
    carry_pinned_routing,
    check_revision,
    graph_version,
    occupied_namespace_error,
    stored_document,
    with_stored_routing,
};
pub(crate) use request_access::compute_upstream_cache_namespace;
pub(crate) use request_id::{
    RequestId,
    generate_request_id,
    is_valid_request_id,
};
pub(crate) use routing::state_and_router;
pub(crate) use tar_variants::NAMESPACE as TAR_VARIANT_CACHE_NAMESPACE;
pub(crate) use tcp_listener::PeerAddr;

pub(crate) use self::{
    keyed_semaphores::{
        KeyedPermit,
        KeyedSemaphores,
    },
    routing::RequestDeadline,
    striped_locks::StripedLocks,
};

mod lifecycle;
mod log_routes;
mod release_record_logs;
use lifecycle::load_active_osv_index;

mod tcp_listener;
mod uuid_v4;
use tcp_listener::NodelayTcpListener;

mod pnpr_protocol;
use pnpr_protocol::{
    pnpr_protocols_disabled,
    serve_artifact_blob,
    serve_artifact_blob_size,
    serve_npm_handshake,
    serve_pnpr_handshake,
    serve_publish_artifact,
    serve_resolve,
    serve_resolve_artifacts,
    serve_upload_artifact_blob,
    serve_verify_lockfile,
};

mod pipeline_runs;
use pipeline_runs::{
    serve_get_pipeline_run,
    serve_list_pipeline_runs,
    serve_pipeline_ui,
    serve_publish_pipeline_run,
};

mod organizations;
use organizations::{
    get_org_teams,
    get_team_members,
    serve_org_packages,
};

mod package_search;
use package_search::{
    DiscoverySource,
    SearchPage,
    discovery_sources,
    hosted_search_names,
    serve_search,
};

mod release_age;
use release_age::{
    PublishTime,
    ReleaseAgeFilter,
    ensure_packument_version_allowed,
    ensure_upstream_version_allowed,
    filter_source_packument,
    may_hold_back,
    needs_publish_time,
    record_dist_tags,
    upstream_policy,
};

mod osv_filtering;
use osv_filtering::{
    ensure_osv_allowed,
    filter_osv_vulnerable_dist_tags,
    filter_osv_vulnerable_versions,
    is_osv_vulnerable_packument_version,
    resolve_version_or_tag,
};

mod tar_registry;
use tar_registry::{
    DistView,
    describe_tar,
    describe_tars,
    dist_view,
    is_tar_registry,
    restore_tgz_integrities,
    split_package_identifier,
    tar_integrities_of,
    tgz_integrity_key,
};

mod tar_responses;
use tar_responses::{
    CachedTgz,
    MAX_CONCURRENT_TAR_DECODES,
    TarSource,
    TgzTrust,
    stored_tar_response,
    tar_decode_limit,
    tar_integrity_of_each_chunk,
    tar_integrity_within,
    tar_resource_integrity,
    tar_response,
};

mod version_tarballs;
use version_tarballs::{
    VersionTgzCache,
    serve_package_tarball,
};

mod tar_variants;
use tar_variants::{
    TarCopy,
    TarVariantQueue,
    open_variant,
};

mod conditional_requests;
mod package_responses;
mod split_packuments;
use package_responses::{
    DistBlock,
    PackumentDists,
    PublishTimes,
    TarballDist,
    declared_tarball_integrity,
    expected_tarball_dist,
    expected_timed_tarball_dist,
    packument_bytes_response,
    packument_response,
    tarball_integrity_error,
    tarball_response,
    tarball_stream_error,
    tarball_stream_error_for_package,
    with_generation,
};

mod package_reads;
use package_reads::{
    HostedGate,
    RegistrySource,
    default_registry_target,
    hosted_gate,
    hosted_read_namespace,
    resolve_ecosystem_source,
    resolve_registry_source,
    resolves_to_private_source,
    serve_hosted_version_blob,
    serve_packument,
    serve_registry_tarball,
    serve_tarball,
    serve_version_manifest,
};

mod revision_tarballs;
use revision_tarballs::serve_revision_tarball;

mod upstream_tarballs;
use upstream_tarballs::{
    BackgroundTarScans,
    BoundTarballDists,
    TarballOrigin,
    UpstreamTarball,
    cached_upstream_tarball,
    serve_bound_upstream_tarball,
    serve_tarball_via_upstream,
    tarball_cache_name,
};

mod upstream_integrity;
mod upstream_packuments;
use upstream_packuments::{
    PackumentRefetches,
    PackumentWriteOrder,
    load_packument_for_read,
    load_upstream_packument,
    read_source_packument,
    recover_stale_upstream_packument,
    reload_source_packument_lacking_version,
    reload_upstream_packument_lacking_version,
    serve_packument_via_upstream,
};

mod request_access;
use request_access::{
    authorized_upstream,
    require_admin,
    require_artifact_caller,
    require_caller,
    require_pipeline_caller,
    require_resolver_caller,
    revision_source_registry,
    single_authorization_header,
    upstream_cache_namespace,
};

mod restrictions;
mod tokens;
mod user_accounts;

mod attestations;
mod authentication;
mod batch;
mod cargo;
mod client_ip;
mod compiler_cache;
mod documents;
mod files;
mod health;
use health::shutdown_signal;
mod keyed_semaphores;
mod local_registry;
mod managed_state;
mod maven;
mod metrics;
mod notes;
mod oci;
mod oidc;
mod owner_access;
use owner_access::CallerOwners;
mod package_mutation;
mod package_owners;
mod publications;
mod publishing;
mod pypi;
mod rate_limit;
use rate_limit::LoginRateLimiter;
mod registry_directory;
mod registry_graph;
mod request_id;
mod routing;
mod scim;
mod security_audit;
mod session_store;
mod singleflight;
use singleflight::Singleflight;
mod grant_admin;
mod grant_directory;
mod staged;
mod staged_archives;
mod step_up;
mod striped_locks;
mod team_access;
mod team_directory;
mod team_mutations;
mod user_admin;
mod web_login;
mod web_ui;

#[cfg(test)]
mod tests;

use self::{
    authentication::{
        Action,
        AuthedCaller,
        AuthorizationDecision,
        Credential,
        Ownership,
        allows_with_ownership,
        authenticate,
        authorize,
        authorize_against_packument,
        authorize_package,
        authorize_package_write,
        authorize_with_ownership,
        authorize_without_owners,
        needs_package_owners,
    },
    ecosystem::{
        addressed_registry,
        caller_scoped,
        caller_scoped_record,
        registry_endpoint,
    },
    package_mutation::{
        delete_package,
        delete_tarball,
        get_dist_tags,
        remove_dist_tag,
        set_dist_tag,
        update_packument,
    },
    publishing::{
        PublishTarget,
        check_publish_tombstone,
        publish_package,
        resolve_publish_target_for,
        routes_to_upstream,
        stage_publish,
        validate_publish_doc,
    },
    routing::{
        metrics_listener_router,
        router_with_auth_and_osv,
    },
};

use axum::{
    Router,
    body::Body,
    extract::{
        FromRequestParts,
        Path,
        RawPathParams,
        Request,
        State,
        connect_info::Connected,
        rejection::RawPathParamsRejection,
    },
    http::{
        HeaderMap,
        StatusCode,
        header,
        request::Parts,
    },
    middleware::Next,
    response::{
        IntoResponse,
        Response,
    },
    serve::IncomingStream,
};
use indexmap::IndexMap;
use pnpr_auth::{
    AuthState,
    UpsertOutcome,
};
use pnpr_config::{
    Config,
    HostedConfig,
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_registry::{
    ConcreteKind,
    Ecosystem,
    Registry,
    Resolved,
};
use pnpr_storage::{
    Storage,
    publish::{
        iso_from_unix_millis,
        now_iso,
    },
    streaming,
};

use pnpr_upstream::{
    CacheValidators,
    FetchOutcome,
    PackumentFetch,
    Upstream,
    UpstreamTarballRoute,
    abbreviate_packument,
    extract_upstream_revision_integrity,
    extract_upstream_version_manifest,
    extract_version_manifest,
    rewrite_tarball_urls,
    rewrite_upstream_tarball_urls,
    tarball_basename_for_package,
};
use serde::{
    Deserialize,
    Deserializer,
    de::{
        IgnoredAny,
        MapAccess,
        Visitor,
    },
};
use serde_json::{
    Map,
    Value,
    json,
};
use ssri::Integrity;
use std::{
    collections::HashSet,
    fmt,
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};

/// MIME the npm registry uses for the abbreviated install-v1 form.
/// Matches what pacquet (and pnpm/npm/yarn) send in `Accept` when
/// resolving for an install; see pacquet's
/// `resolving-npm-resolver::ACCEPT_ABBREVIATED_DOC`. Returning the
/// full document instead bloats the wire by 2-10× on packuments with
/// long version histories.
const ABBREVIATED_CONTENT_TYPE: &str = "application/vnd.npm.install-v1+json";

/// The response header that carries the namespace generation a hosted package
/// view was rendered from, or that a mutation committed, as
/// `<namespace>:<generation>`. Only a metadata backend that tracks generations
/// sends it.
const GENERATION_HEADER: &str = "pnpr-generation";

/// Cap publish bodies at 100 MiB. The default axum body limit is
/// 2 MiB, far too small for a real package, npm itself caps publish
/// at 100 MiB and verdaccio inherits that limit. We apply it via
/// [`axum::extract::DefaultBodyLimit::max`] on the router rather than on each
/// route, so future write endpoints inherit the same ceiling. The cap on a
/// tarball fetched from an upstream is the configured
/// [`pnpr_config::HttpConfig::max_tarball_bytes`] instead.
const MAX_PUBLISH_BODY_BYTES: usize = 100 * 1024 * 1024;

/// Cap adduser/login bodies far below the publish ceiling. The body is a
/// small couchdb-user JSON document, and login is the one body-accepting
/// endpoint reachable anonymously on every tier, letting it inherit the
/// 100 MiB publish limit would hand unauthenticated callers a cheap
/// buffer-and-parse amplifier.
const MAX_LOGIN_BODY_BYTES: usize = 64 * 1024;

/// Cap on a team mutation body, which names one team or one user.
const MAX_TEAM_BODY_BYTES: usize = 64 * 1024;

/// The `PoC` accepts blobs inline on artifact publication. Keep the buffered
/// request at the same ceiling as an npm package publish.
const MAX_ARTIFACT_PUBLISH_BODY_BYTES: usize = MAX_PUBLISH_BODY_BYTES;
const MAX_ARTIFACT_RESOLVE_BODY_BYTES: usize = 16 * 1024 * 1024;
const MAX_RESOLVE_BODY_BYTES: usize = 32 * 1024 * 1024;
/// A pipeline run record is a summary plus a bounded event stream; well
/// under this in practice, with the ceiling guarding against a hostile
/// client rather than a large workspace.
const MAX_PIPELINE_RUN_BODY_BYTES: usize = 4 * 1024 * 1024;
mod cdn;
mod state;
use state::AppInner;

#[derive(Clone)]
pub(super) struct AppState {
    pub(super) inner: Arc<AppInner>,
}

impl AppState {
    /// The most bytes one tarball fetched from an upstream may hold. See
    /// [`pnpr_config::HttpConfig::max_tarball_bytes`].
    fn max_tarball_bytes(&self) -> u64 {
        self.inner.config.http.max_tarball_bytes
    }

    pub(crate) fn mark_shutting_down(&self) {
        self.inner.shutting_down.store(true, std::sync::atomic::Ordering::Release);
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.inner.shutting_down.load(std::sync::atomic::Ordering::Acquire)
    }
}

/// Build the axum [`Router`] with in-memory auth state. Convenient
/// for tests and for callers that don't want disk-backed users,
/// [`serve`] is the production entry point and goes through
/// [`router_with_auth`] with an [`AuthState::load`]-ed bundle so a
/// corrupted htpasswd file surfaces as a startup error.
///
/// The 2- and 3-segment routes do dispatch inside the handler rather
/// than registering overlapping parametric routes, matchit can't
/// disambiguate `/{scope}/{name}` from `/{name}/{version}` at the
/// router level, so we take both via one handler that branches on
/// the `@` prefix and the literal-`-` segment.
pub fn router(config: Config) -> Router {
    let max_users = config.identity.auth.users.max_users;
    router_with_auth(config, AuthState::in_memory_with_max_users(max_users))
}

/// Fallible counterpart to [`router`]: surfaces an invalid config, an
/// unloadable OSV database (when `osv.enabled`), and hosted-store settings
/// that don't build a client as errors instead of panicking, for embedders
/// that build the router directly rather than via [`serve`].
pub fn try_router(config: Config) -> pnpr_error::Result<Router> {
    let max_users = config.identity.auth.users.max_users;
    try_router_with_auth(config, AuthState::in_memory_with_max_users(max_users))
}

/// Like [`router`] but with a caller-supplied [`AuthState`].
///
/// # Panics
///
/// Panics if the config is invalid, an enabled OSV database can't load, or
/// the hosted object store's settings don't build a client. Call
/// [`try_router_with_auth`] to handle these as recoverable errors.
pub fn router_with_auth(config: Config, auth: AuthState) -> Router {
    try_router_with_auth(config, auth)
        .expect("pnpr config must be valid, and any enabled OSV database and hosted-store client must build, before building the router")
}

/// Fallible counterpart to [`router_with_auth`].
pub fn try_router_with_auth(mut config: Config, auth: AuthState) -> pnpr_error::Result<Router> {
    crate::config_validation::validate_startup_config(&mut config)?;
    let osv_index = load_active_osv_index(&config)?;
    router_with_auth_and_osv(config, auth, osv_index)
}

/// The request URI as recorded in the access log. npm's logout protocol
/// (`DELETE .../-/user/token/{token}`, path-less or under a `/~<prefix>/`)
/// puts the raw bearer token in the URL path, and a reusable credential
/// must never reach a log line, so everything after that marker is
/// redacted. Web login polling (`/-/v1/login/poll/{token}`) is also
/// redacted, and OIDC callback queries are omitted.
/// Other URIs are logged verbatim; a false positive (a registry path that
/// merely embeds the marker) is redacted too, which only costs log detail
/// on a request no route serves.
fn loggable_uri(uri: &axum::http::Uri) -> String {
    let path = uri.path();
    if path.starts_with("/-/oidc/") {
        return path.to_string();
    }
    const TOKEN_MARKER: &str = "/-/user/token/";
    const POLL_MARKER: &str = "/-/v1/login/poll/";
    if let Some(index) = path.find(TOKEN_MARKER) {
        return format!("{}<redacted>", &path[..index + TOKEN_MARKER.len()]);
    }
    if let Some(index) = path.find(POLL_MARKER) {
        return format!("{}<redacted>", &path[..index + POLL_MARKER.len()]);
    }
    uri.to_string()
}

// Account routes, adduser/login, whoami, profile, token list and
// revocation, logout. Mounted on every tier (see the router construction
// in `router_with_auth_and_osv`), each with a `/~<name>/`-addressed twin.

/// The registry a `~<name>` path segment addresses, or `None` for a segment
/// that is not one. A bare `~` names no registry, so it reads as "not a
/// registry prefix" rather than as an empty name; every caller then treats
/// it the way it treats `foo`.
#[allow(dead_code, reason = "helper used across server tiers and in tests")]
pub(super) fn tilde_registry(segment: &str) -> Option<&str> {
    segment
        .strip_prefix('~')
        .filter(|registry| !registry.is_empty())
}

/// The registry a request addressed through a leading `/~<name>/`, or `None`
/// when it arrived on the path-less base.
///
/// Every route that answers under a registry prefix is registered twice (once
/// bare, once under `/~{registry}`) pointing at the same handler. This
/// extractor is what tells the two apart, so a handler states once that it is
/// prefix-aware instead of needing a near-identical twin.
///
/// A bare `~` names no registry, so it rejects with 404 rather than reading as
/// the path-less base.
pub(super) struct TargetRegistry(pub(super) Option<String>);

impl<RouterState: Send + Sync> FromRequestParts<RouterState> for TargetRegistry {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &RouterState,
    ) -> Result<Self, Self::Rejection> {
        // `RawPathParams` reports only what the matched route captured, so an
        // absent `prefix` means this is the bare registration rather than a
        // prefixed request that happened to omit the segment.
        let params = RawPathParams::from_request_parts(parts, &()).await
            .map_err(|err| {
                match err {
                    // The client sent a segment that percent-decodes to invalid
                    // UTF-8. It cannot be a registry name, so answer it the same
                    // 404 every other malformed prefix gets rather than a 500, a
                    // bad URL is not a server fault, and rendering it as one would
                    // also let a client fill the error log.
                    RawPathParamsRejection::InvalidUtf8InPathParam(_) => RegistryError::NotFound,
                    // The matched route registered no path parameters at all, which
                    // means the route table and this extractor disagree. Fail closed
                    // rather than serve the request as if it named no registry.
                    rejection => RegistryError::Internal {
                        reason: format!("path params unavailable: {rejection}"),
                    },
                }
                .into_response()
            })?;
        let Some((_, registry)) = params
            .iter()
            .find(|(name, _)| *name == "registry")
        else {
            return Ok(Self(None));
        };
        if !pnpr_package_name::is_safe_path_segment(registry) {
            return Err(RegistryError::NotFound.into_response());
        }
        Ok(Self(Some(registry.to_string())))
    }
}

/// Await `fut`, emitting its duration as a `pnpr::serve_timing` debug event
/// (`phase`, `package`, `elapsed_us`).
///
/// Enabling that target, `RUST_LOG=pnpr::serve_timing=debug`, or a pnpr `log:`
/// level of `debug`/`trace`, turns the upstream serve paths into a per-request
/// profile of where time goes: the upstream packument/tarball fetch vs the
/// on-disk cache read. Near zero-cost when the target is disabled: the
/// only always-on work is one `Instant::now()`; the field values (including
/// `elapsed`) are computed only when the event is enabled.
async fn timed<Fut: Future>(phase: &'static str, package: &str, fut: Fut) -> Fut::Output {
    let start = std::time::Instant::now();
    let out = fut.await;
    tracing::debug!(
        target: "pnpr::serve_timing",
        phase,
        package,
        elapsed_us = u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX),
    );
    out
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    let bytes = serde_json::to_vec(body).expect("static-shape JSON serializes");
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(bytes))
        .expect("static-shape response always builds")
}

/// Deserialize a client JSON request body, returning [`RegistryError::BadRequest`]
/// on malformed input. [`RegistryError::Json`] answers `502 Bad Gateway` and is
/// reserved for upstream and stored documents.
fn parse_json_body<'a, Payload: Deserialize<'a>>(body: &'a [u8]) -> Result<Payload, RegistryError> {
    serde_json::from_slice(body)
        .map_err(|err| RegistryError::BadRequest { reason: format!("invalid request body: {err}") })
}

struct JsonObject;

impl<'de> Deserialize<'de> for JsonObject {
    fn deserialize<Input: Deserializer<'de>>(deserializer: Input) -> Result<Self, Input::Error> {
        struct ObjectVisitor;

        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = JsonObject;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<Access: MapAccess<'de>>(
                self,
                mut map: Access,
            ) -> Result<Self::Value, Access::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(JsonObject)
            }
        }

        deserializer.deserialize_map(ObjectVisitor)
    }
}

/// Mark a response as caller-scoped and uncacheable. Authenticated endpoints
/// can return per-user data keyed on the `Authorization` header, so a shared
/// HTTP cache that ignored `Vary` could hand one caller's data to another.
/// Apply this to every response branch so intermediaries cannot cache errors
/// either.
fn private_no_cache(response: Response) -> Response {
    private_no_cache_with(response, CacheSignal::NoStore)
}

/// [`private_no_cache`], additionally keeping an existing `immutable` signal
/// beside the gating. Used for release records: an accepted record never
/// changes at its address, and a client's own disk cache must be able to
/// tell it apart from one that may still gain facts derived from the
/// archive later.
fn private_no_cache_keep_immutable(response: Response) -> Response {
    private_no_cache_with(response, CacheSignal::NoStoreImmutable)
}

/// The cache-control a caller-gated response gets.
#[derive(Clone, Copy)]
enum CacheSignal {
    NoStore,
    NoStoreImmutable,
}

fn has_immutable_directive(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(header::CACHE_CONTROL)
        .map(axum::http::HeaderValue::to_str)
        .and_then(Result::ok)
        .is_some_and(|value| {
            value
                .split(',')
                .map(str::trim)
                .any(|d| d.eq_ignore_ascii_case("immutable"))
        })
}

fn private_no_cache_with(mut response: Response, signal: CacheSignal) -> Response {
    use axum::http::HeaderValue;
    let headers = response.headers_mut();
    let cache_control = match signal {
        CacheSignal::NoStoreImmutable if has_immutable_directive(headers) => {
            "private, no-store, immutable"
        }
        CacheSignal::NoStore | CacheSignal::NoStoreImmutable => "private, no-store",
    };
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_control));
    merge_authorization_vary(headers);
    response
}

fn merge_authorization_vary(headers: &mut axum::http::HeaderMap) {
    use axum::http::HeaderValue;
    if let Some(existing) = headers.get(header::VARY) {
        if let Ok(existing_str) = existing.to_str()
            && !existing_str.contains("Authorization")
        {
            let combined = format!("{existing_str}, Authorization");
            if let Ok(val) = HeaderValue::from_str(&combined) {
                headers.insert(header::VARY, val);
            }
        }
    } else {
        headers.insert(header::VARY, HeaderValue::from_static("Authorization"));
    }
}

/// The npm hosted storage view for `namespace`, or the default npm slice when
/// `namespace` is `None`.
fn hosted_storage(state: &AppState, namespace: Option<&str>) -> Storage {
    state.inner.storage.for_hosted(namespace.unwrap_or(""), pnpr_registry::Ecosystem::Npm)
}

// Helpers.

/// Resolve the hosted storage namespace a non-publish write (dist-tag,
/// unpublish, packument update) targets, or the [`Response`] to return. A
/// write routes like a publish: through the addressed `/~<name>/` (or,
/// path-less, the default-target registry) to a hosted registry, rejecting a name
/// routed to an upstream and 404ing when the path-less base has no default
/// target or no grant lets the caller read the registry.
fn resolve_write_target(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    name: &CanonicalPackageName,
) -> Result<WriteTarget, RegistryError> {
    resolve_write_target_for(state, identity, registry, Ecosystem::Npm, name)
}

/// [`resolve_write_target`] for one ecosystem's surface.
fn resolve_write_target_for(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    ecosystem: Ecosystem,
    name: &CanonicalPackageName,
) -> Result<WriteTarget, RegistryError> {
    match resolve_publish_target_for(state, identity, registry, ecosystem, name.as_str()) {
        PublishTarget::Hosted { source, namespace } => Ok(WriteTarget { source, namespace }),
        PublishTarget::Reject(reason) => Err(RegistryError::BadRequest { reason }),
        PublishTarget::Denied(response) => Err(response),
        PublishTarget::NotFound => Err(RegistryError::NotFound),
    }
}

/// The hosted registry a write resolved to: its name (for the grant lookup)
/// and its storage namespace.
struct WriteTarget {
    source: String,
    namespace: String,
}

fn not_found() -> Response {
    RegistryError::NotFound.into_response()
}
