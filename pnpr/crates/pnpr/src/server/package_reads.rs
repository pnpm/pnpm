pub(super) use version_documents::serve_version_manifest;

use super::{
    AppState,
    authentication::{
        Action,
        authorize,
    },
    ecosystem::{
        addressed_registry,
        caller_scoped,
        caller_scoped_record,
        registry_endpoint,
    },
    not_found,
    osv_filtering::{
        ensure_osv_allowed,
        is_osv_vulnerable_packument_version,
        resolve_version_or_tag,
    },
    package_responses::{
        PackumentRequest,
        packument_response,
        processing::{
            PackumentSource,
            admission::DocumentSource,
        },
        tarball_response,
    },
    tar_registry::{
        DistView,
        dist_view,
        is_tar_registry,
        tar_integrities_of,
    },
    upstream_packuments::{
        read_source_packument,
        reload_source_packument_lacking_version,
        serve_packument_via_upstream,
    },
    upstream_tarballs::serve_tarball_via_upstream,
};
use axum::{
    http::HeaderMap,
    response::{
        IntoResponse,
        Response,
    },
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_registry::{
    ConcreteKind,
    Ecosystem,
    Resolved,
};
use pnpr_upstream::{
    extract_upstream_version_manifest,
    extract_version_manifest,
};
use serde_json::Value;

mod version_documents;

// Handler bodies.

pub(super) async fn serve_packument(
    state: &AppState,
    identity: &Identity,
    headers: HeaderMap,
    registry: Option<&str>,
    raw_name: &str,
    query: Option<&str>,
) -> Response {
    let Some(target) = addressed_registry(state, registry, Ecosystem::Npm) else {
        return not_found();
    };
    let base = registry_endpoint(state, Ecosystem::Npm, registry);
    let for_write = query.is_some_and(|query| {
        url::form_urlencoded::parse(query.as_bytes())
            .any(|(key, value)| key == "write" && value == "true")
    });
    let request =
        if for_write { PackumentRequest::Write } else { PackumentRequest::Read(&headers) };
    let response =
        serve_registry_packument(state, identity, request, &target, raw_name, &base).await;
    match request {
        PackumentRequest::Write => super::private_no_cache(response),
        PackumentRequest::Read(_) => {
            caller_scoped(state, Ecosystem::Npm, registry, Some(raw_name), response)
        }
    }
}

// Registry dispatch. A `/~<name>/` request resolves the package to
// exactly one concrete origin through the validated registry graph
// ([`pnpr_registry`]) and serves it there, authoritatively. Every concrete
// registry's declared `patterns:` are enforced here, before storage or any
// upstream is consulted, on the direct address and through a router alike; a
// router selects the first source whose patterns claim the name. An unclaimed
// name is a definitive 404 (never a fall-through to another origin), and a
// selected-but-unavailable upstream surfaces an *error* rather than a 404
// (the via-upstream path returns `UpstreamUnavailable`), so a down private
// source can never be reported as "not found" and pushed onto a public origin
// one layer out.

/// The concrete origin a `/~<name>/` request resolved to, owned so it can be
/// held across an `await` without borrowing the config.
pub(super) enum RegistrySource {
    /// An upstream registry (public or private), served via its `/~<source>/`
    /// upstream machinery. The id is a key in [`pnpr_config::RoutingConfig::upstreams`](pnpr_config::RoutingConfig::upstreams).
    Upstream(String),
    /// A hosted registry, served from the hosted store.
    Hosted(String),
    /// No declared namespace claims the package, the addressed registry's
    /// patterns don't cover it, or none of a router's sources claim it. A
    /// definitive 404 on reads; writes reject it with a reason instead, so a
    /// typo'd scope fails loudly rather than 404-ing later.
    Unclaimed,
    /// The registry id is unknown, a definitive not-found with no fall-through.
    NotFound,
}

/// The registry the path-less base (`https://<pnpr>/`) aliases, owned so it can be
/// held across an `await`. `None` disables the path-less base entirely, the
/// bare host has no registry and every request is a not-found, so clients must
/// address a `/~<name>/`.
pub(super) fn default_registry_target(state: &AppState, ecosystem: Ecosystem) -> Option<String> {
    state
        .routing()
        .registries
        .default_for(ecosystem)
        .map(str::to_string)
}

/// Resolve an npm request; see [`resolve_ecosystem_source`].
pub(super) fn resolve_registry_source(
    state: &AppState,
    registry: &str,
    package: &str,
) -> RegistrySource {
    resolve_ecosystem_source(state, registry, Ecosystem::Npm, package)
}

/// Resolve `package` through `registry` for one ecosystem's surface: only
/// the sources that speak that ecosystem's protocol are considered.
pub(super) fn resolve_ecosystem_source(
    state: &AppState,
    registry: &str,
    ecosystem: Ecosystem,
    package: &str,
) -> RegistrySource {
    match state.routing().registries.resolve(registry, ecosystem, package) {
        Resolved::Concrete {
            registry,
            kind: ConcreteKind::Upstream,
        } => RegistrySource::Upstream(registry.to_string()),
        Resolved::Concrete {
            registry,
            kind: ConcreteKind::Hosted,
        } => RegistrySource::Hosted(registry.to_string()),
        // An unclaimed name is definitive, never a fall-through to another
        // origin, and never a storage or upstream consultation.
        Resolved::Unclaimed => RegistrySource::Unclaimed,
        // The graph is the only dispatch table: server construction folds
        // every configured upstream into it (`ensure_valid_registry_graph`), so
        // a name it doesn't know is a definitive not-found; there is no
        // upstream-table side door that would skip namespace enforcement.
        Resolved::UnknownRegistry => RegistrySource::NotFound,
    }
}

/// Whether the concrete origin `package` resolves to through `registry` serves
/// caller-gated content: a hosted package anonymous callers may not read, or
/// an upstream registry that sends a credential. Responses from such
/// an origin vary by `Authorization` and must never land in a shared HTTP
/// cache, whichever URL surface (path-less or `/~<name>/`) served them.
pub(super) fn resolves_to_private_source(
    state: &AppState,
    registry: &str,
    ecosystem: Ecosystem,
    package: &str,
) -> bool {
    match resolve_ecosystem_source(state, registry, ecosystem, package) {
        RegistrySource::Hosted(source) => state
            .routing()
            .hosted
            .get(&source)
            .is_some_and(|hosted| {
                !hosted.rules
                    .snapshot()
                    .for_package(package)
                    .access
                    .admits_every_identity()
            }),
        // A private upstream sends a credential, so what it answers is never
        // shared between callers. A public one can still gate a name by grant.
        RegistrySource::Upstream(source) => state
            .routing()
            .upstreams
            .get(&source)
            .is_some_and(|upstream| {
                !upstream.public
                    || !upstream.rules
                        .snapshot()
                        .for_package(package)
                        .access
                        .admits_every_identity()
            }),
        RegistrySource::Unclaimed | RegistrySource::NotFound => false,
    }
}

/// Serve a packument addressed to `/~<name>/<pkg>` through the registry graph.
async fn serve_registry_packument(
    state: &AppState,
    identity: &Identity,
    request: PackumentRequest<'_>,
    registry: &str,
    raw_name: &str,
    tarball_base: &str,
) -> Response {
    let name = match CanonicalPackageName::parse(raw_name, pnpr_package_name::Ecosystem::Npm) {
        Ok(n) => n,
        Err(err) => return err.into_response(),
    };
    // `tarball_base` is the URL the *client* addressed (the path-less host or a
    // `/~<name>/`), not the resolved source's `/~<source>/`. The served
    // packument's `dist.tarball` URLs must stay canonical for that base so a
    // client's lockfile drops them, persisting the resolved source path would
    // bake the registry name in and break lockfile portability.
    let resolved_source = resolve_registry_source(state, registry, name.as_str());
    let routing = state.routing();
    let view = dist_view(state, &routing, registry, &resolved_source, None);
    match &resolved_source {
        RegistrySource::Upstream(source) => {
            // The upstream registry's per-package rules gate every served
            // read, so an access-gated name can't be read even through a
            // public upstream. Checked before serving so the decision
            // precedes any existence-revealing signal like an OSV 403.
            if let Err(err) =
                authorize(state, identity, &resolved_source, name.as_str(), Action::Read)
            {
                return err.into_response();
            }
            let headers = match request {
                PackumentRequest::Read(headers) => headers,
                PackumentRequest::Write => &HeaderMap::new(),
            };
            serve_packument_via_upstream(
                state,
                identity,
                headers,
                source,
                &name,
                tarball_base,
                view,
            )
            .await
        }
        // A hosted denial answers as `hosted_gate` decides: a not-found mask
        // for a caller who reads nothing in the registry, a loud denial
        // otherwise, so clients can prompt for auth.
        RegistrySource::Hosted(source) => {
            serve_hosted_packument(state, identity, request, source, &name, tarball_base, view)
                .await
        }
        RegistrySource::Unclaimed | RegistrySource::NotFound => not_found(),
    }
}

/// Serve a tarball addressed to `/~<name>/<pkg>/-/<file>` through the registry
/// graph. Routing is deterministic by package name, so the tarball resolves to
/// the same concrete source the packument did.
pub(super) async fn serve_registry_tarball(
    state: &AppState,
    identity: &Identity,
    registry: &str,
    raw_name: &str,
    filename: &str,
) -> Response {
    let name = match CanonicalPackageName::parse(raw_name, pnpr_package_name::Ecosystem::Npm) {
        Ok(n) => n,
        Err(err) => return err.into_response(),
    };
    let resolved_source = resolve_registry_source(state, registry, name.as_str());
    match &resolved_source {
        RegistrySource::Upstream(source) => {
            // Per-package rules before serving; see `serve_registry_packument`.
            if let Err(err) =
                authorize(state, identity, &resolved_source, name.as_str(), Action::Read)
            {
                return err.into_response();
            }
            serve_tarball_via_upstream(state, identity, source, name.as_str(), filename).await
        }
        // A hosted denial is a not-found mask, inside `serve_hosted_tarball`;
        // see `serve_registry_packument`.
        RegistrySource::Hosted(source) => {
            serve_hosted_tarball(state, identity, source, &name, filename).await
        }
        RegistrySource::Unclaimed | RegistrySource::NotFound => not_found(),
    }
}

/// How a hosted registry answers a read of `package` for `identity`:
/// admitted with the storage namespace to read from, or denied one of two
/// ways. The two denial shapes preserve the two authorization tiers the
/// merged `packages:` map folds together: an **explicit** entry's `access`
/// is declared, discoverable config (deny loudly (401/403, so a client can
/// prompt for credentials, the registry-mock `needs-auth` contract)) while
/// the registry-level **default** masks as not-found, so a blanket-private
/// registry never reveals which names exist.
pub(super) enum HostedGate {
    Allowed(String),
    /// The registry default denies the caller: indistinguishable from an
    /// absent package.
    MaskNotFound,
    /// The caller may read the registry but not this package: 401 for an
    /// anonymous caller (authenticate and retry), 403 for an authenticated
    /// one outside the allowed set.
    Denied(RegistryError),
}

/// Evaluate the hosted read gate: whether a grant lets the caller read the
/// package gates reads and the write routing alike, a caller who may not read a
/// hosted package may not publish, tag, or unpublish it either.
pub(super) fn hosted_gate(
    state: &AppState,
    identity: &Identity,
    source: &str,
    package: &str,
) -> HostedGate {
    let routing = state.routing();
    let Some(hosted) = routing.hosted.get(source) else {
        return HostedGate::MaskNotFound;
    };
    let rules = hosted.rules.snapshot();
    let effective = rules.for_package(package);
    if effective.access.allows(identity) {
        return HostedGate::Allowed(hosted.namespace.clone());
    }
    // Loud denial only inside a registry the caller may see: it may read
    // something there, though not this name. A caller who may read nothing in
    // the registry gets the mask below, so a name is not an existence probe.
    if rules.any_access_admits(identity) {
        return HostedGate::Denied(match identity {
            Identity::Anonymous => {
                RegistryError::Unauthenticated { resource: format!("package {package:?}") }
            }
            Identity::User { username, .. } => RegistryError::Forbidden {
                user: username.clone(),
                action: "access",
                resource: format!("package {package:?}"),
            },
            _ => RegistryError::Unauthenticated { resource: format!("package {package:?}") },
        });
    }
    HostedGate::MaskNotFound
}

/// [`hosted_gate`] flattened to a `Result` for the readers: the namespace to read
/// from, or the response to answer with.
pub(super) fn hosted_read_namespace(
    state: &AppState,
    identity: &Identity,
    source: &str,
    package: &str,
) -> Result<String, RegistryError> {
    match hosted_gate(state, identity, source, package) {
        HostedGate::Allowed(namespace) => Ok(namespace),
        HostedGate::MaskNotFound => Err(RegistryError::NotFound),
        HostedGate::Denied(err) => Err(err),
    }
}

async fn serve_hosted_packument(
    state: &AppState,
    identity: &Identity,
    request: PackumentRequest<'_>,
    source: &str,
    name: &CanonicalPackageName,
    tarball_base: &str,
    view_options: DistView<'_>,
) -> Response {
    let namespace = match hosted_read_namespace(state, identity, source, name.as_str()) {
        Ok(namespace) => namespace,
        Err(err) => return err.into_response(),
    };
    let max_age = state.inner.config.http.packument_ttl.as_secs();
    // A hosted registry has no upstream fallback: a package it does not host is a
    // definitive not-found. Reads come from its storage namespace.
    let response = async {
        let storage = state.inner.storage.for_hosted(&namespace, pnpr_registry::Ecosystem::Npm);
        let view = match request {
            PackumentRequest::Write => {
                let target = RegistrySource::Hosted(source.to_owned());
                authorize_write_read(state, identity, &target, name, &namespace).await?;
                storage.read_current_hosted_package_view(name).await?
            }
            PackumentRequest::Read(_) => storage.read_hosted_package_view(name).await?,
        };
        let Some(view) = view else { return Ok(not_found()) };
        let table = match request {
            PackumentRequest::Write => storage.refresh_tar_integrities(name).await?,
            PackumentRequest::Read(_) => storage.read_tar_integrities(name).await?,
        };
        let view_options = DistView { tar_integrities: Some(&table), ..view_options };
        let response = packument_response(
            name,
            PackumentSource {
                bytes: axum::body::Bytes::from_owner(view.bytes),
                generation: Some(view.generation.clone()),
            },
            tarball_base,
            view_options,
            state,
            request,
            max_age,
        )
        .await?;
        Ok::<_, RegistryError>(super::package_responses::with_generation(
            response,
            Some(&view.generation),
        ))
    };
    state.inner.packuments.admissions
        .serve(DocumentSource::Stored, response)
        .await
        .unwrap_or_else(IntoResponse::into_response)
}

async fn authorize_write_read(
    state: &AppState,
    identity: &Identity,
    source: &RegistrySource,
    name: &CanonicalPackageName,
    namespace: &str,
) -> Result<(), RegistryError> {
    if matches!(identity, Identity::Anonymous) {
        return Err(RegistryError::Unauthenticated { resource: name.as_str().to_owned() });
    }
    super::authentication::authorize_package_write(
        state,
        identity,
        source,
        name.as_str(),
        namespace,
    )
    .await
}

pub(super) async fn serve_hosted_tarball(
    state: &AppState,
    identity: &Identity,
    source: &str,
    name: &CanonicalPackageName,
    filename: &str,
) -> Response {
    let namespace = match hosted_read_namespace(state, identity, source, name.as_str()) {
        Ok(namespace) => namespace,
        Err(err) => return err.into_response(),
    };
    let (filename, name_version) = match name.parse_tarball_name(filename) {
        Ok(parsed) => parsed,
        Err(err) => return err.into_response(),
    };
    serve_hosted_version_blob(state, &namespace, name, &name_version, &filename).await
}

/// The blob `filename` of `version` in the hosted `namespace`.
pub(super) async fn serve_hosted_version_blob(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
    version: &str,
    filename: &str,
) -> Response {
    if let Err(err) = ensure_osv_allowed(state, name, version) {
        return err.into_response();
    }
    match state.inner.storage
        .for_hosted(namespace, pnpr_registry::Ecosystem::Npm)
        .open_hosted_blob(name, filename)
        .await
    {
        Ok(Some((body, len))) => tarball_response(body, len),
        Ok(None) => not_found(),
        Err(err) => {
            tracing::warn!(?err, package = %name.as_str(), %filename, "hosted tarball open failed");
            err.into_response()
        }
    }
}

pub(super) async fn serve_tarball(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    raw_name: &str,
    filename: &str,
) -> Response {
    let Some(target) = addressed_registry(state, registry, Ecosystem::Npm) else {
        return not_found();
    };
    // A tar registry serves tars only, at `<name>@<version>`.
    if is_tar_registry(state, &target) {
        return not_found();
    }
    let response = serve_registry_tarball(state, identity, &target, raw_name, filename).await;
    caller_scoped(state, Ecosystem::Npm, registry, Some(raw_name), response)
}
