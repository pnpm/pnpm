use super::{
    AppState,
    TargetRegistry,
    authentication::{
        Action,
        AuthedCaller,
        authorize,
    },
    ecosystem::{
        addressed_registry,
        upstream_sources,
    },
    not_found,
    osv_filtering::ensure_osv_allowed,
    package_reads::{
        RegistrySource,
        hosted_read_namespace,
        resolve_registry_source,
    },
    private_no_cache,
    release_age::{
        PublishTime,
        ensure_upstream_version_allowed,
    },
    request_access::{
        authorized_upstream,
        upstream_cache_namespace,
    },
};
use axum::{
    extract::{
        Path,
        State,
    },
    http::{
        StatusCode,
        header,
    },
    response::{
        IntoResponse,
        Response,
    },
};
use pnpr_error::RegistryError;
use pnpr_package_name::{
    CanonicalPackageName,
    Ecosystem,
    is_safe_path_segment,
};
use pnpr_policy::Identity;
use pnpr_storage::publish::extract_predicate_type;
use pnpr_upstream::FetchOutcome;
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
pub(super) struct AttestationsPath {
    pub(super) spec: String,
}

/// `GET /-/npm/v1/attestations/{*spec}` or `GET /~{registry}/-/npm/v1/attestations/{*spec}`.
pub(super) async fn get_attestations(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    TargetRegistry(registry): TargetRegistry,
    Path(path): Path<AttestationsPath>,
) -> Response {
    let spec = path.spec.trim_start_matches('/');
    private_no_cache(serve_attestations(&state, &identity, registry.as_deref(), spec).await)
}

/// `GET /-/npm/v1/keys` or `GET /~{registry}/-/npm/v1/keys`.
pub(super) async fn get_keys(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    TargetRegistry(registry): TargetRegistry,
) -> Response {
    private_no_cache(serve_keys(&state, &identity, registry.as_deref()).await)
}

async fn serve_attestations(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    spec: &str,
) -> Response {
    let Some((raw_pkg, version)) = parse_attestation_spec(spec) else {
        return not_found();
    };
    let Ok(name) = CanonicalPackageName::parse(raw_pkg, Ecosystem::Npm) else {
        return not_found();
    };
    let Some(target) = addressed_registry(state, registry, Ecosystem::Npm) else {
        return not_found();
    };
    let resolved_source = resolve_registry_source(state, &target, name.as_str());
    match &resolved_source {
        RegistrySource::Hosted(source) => {
            serve_hosted_attestations(state, identity, source, &name, version).await
        }
        RegistrySource::Upstream(source) => {
            if let Err(err) =
                authorize(state, identity, &resolved_source, name.as_str(), Action::Read)
            {
                return err.into_response();
            }
            serve_upstream_attestations(state, identity, source, &name, version).await
        }
        RegistrySource::Unclaimed | RegistrySource::NotFound => not_found(),
    }
}

fn parse_attestation_spec(spec: &str) -> Option<(&str, &str)> {
    let (raw_pkg, version) = spec.rsplit_once('@')?;
    // The version reaches the upstream URL verbatim, so it must not carry an
    // escape the upstream would decode into a version other than the screened one.
    if raw_pkg.is_empty() || !is_safe_path_segment(version) || version.contains("..") {
        return None;
    }
    Some((raw_pkg, version))
}

async fn serve_hosted_attestations(
    state: &AppState,
    identity: &Identity,
    source: &str,
    name: &CanonicalPackageName,
    version: &str,
) -> Response {
    let namespace = match hosted_read_namespace(state, identity, source, name.as_str()) {
        Ok(namespace) => namespace,
        Err(err) => return err.into_response(),
    };
    if let Err(err) = ensure_osv_allowed(state, name, version) {
        return err.into_response();
    }
    let filename = name.sigstore_name_for_version(version);
    match super::hosted_storage(state, Some(&namespace)).open_hosted_blob(name, &filename).await {
        Ok(Some((body, _len))) => {
            let bytes = match axum::body::to_bytes(body, 16 * 1024 * 1024).await {
                Ok(bytes) => bytes,
                Err(err) => return RegistryError::Io(std::io::Error::other(err)).into_response(),
            };
            attestation_bundle_response(&bytes)
        }
        Ok(None) => not_found(),
        Err(err) => err.into_response(),
    }
}

fn attestation_bundle_response(bytes: &[u8]) -> Response {
    let bundle: serde_json::Value = match serde_json::from_slice(bytes) {
        Ok(val) => val,
        Err(err) => return RegistryError::Json(err).into_response(),
    };
    let predicate_type = extract_predicate_type(&String::from_utf8_lossy(bytes));
    let response_body = json!({
        "attestations": [
            {
                "predicateType": predicate_type,
                "bundle": bundle,
            }
        ]
    });
    let payload = serde_json::to_vec(&response_body).expect("attestations response serializes");
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(payload))
        .expect("response builds")
}

async fn serve_upstream_attestations(
    state: &AppState,
    identity: &Identity,
    source: &str,
    name: &CanonicalPackageName,
    version: &str,
) -> Response {
    let upstream = match authorized_upstream(state, identity, source, &[name.as_str()]) {
        Ok(u) => u,
        Err(err) => return err.into_response(),
    };
    if let Err(err) = ensure_osv_allowed(state, name, version) {
        return err.into_response();
    }
    let namespace = upstream_cache_namespace(state, source);
    let bound = (&upstream, namespace.as_str(), name);
    if let Err(err) =
        ensure_upstream_version_allowed(state, bound, version, &PublishTime::Unread).await
    {
        return err.into_response();
    }
    let spec = format!("{}@{version}", pnpm_network::encode_package_name(name.as_str()));
    match upstream.get_attestations(&spec).await {
        Ok(FetchOutcome::Ok(bytes)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/json")
            .body(axum::body::Body::from(bytes))
            .expect("upstream attestations response builds"),
        Ok(FetchOutcome::NotFound) => not_found(),
        Err(err) => err.into_response(),
    }
}

async fn serve_keys(state: &AppState, identity: &Identity, registry: Option<&str>) -> Response {
    let Some(target) = addressed_registry(state, registry, Ecosystem::Npm) else {
        return not_found();
    };
    let upstreams = upstream_sources(state, &target, Ecosystem::Npm);
    if let Some(upstream_name) = upstreams.first() {
        let upstream = match authorized_upstream(state, identity, upstream_name, &[]) {
            Ok(u) => u,
            Err(err) => return err.into_response(),
        };
        match upstream.get_keys().await {
            Ok(FetchOutcome::Ok(bytes)) => {
                return Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(axum::body::Body::from(bytes))
                    .expect("upstream keys response builds");
            }
            Ok(FetchOutcome::NotFound) => {}
            Err(err) => return err.into_response(),
        }
    }
    empty_keys_response()
}

fn empty_keys_response() -> Response {
    let payload = serde_json::to_vec(&json!({ "keys": [] })).expect("empty keys serializes");
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(payload))
        .expect("empty keys response builds")
}
