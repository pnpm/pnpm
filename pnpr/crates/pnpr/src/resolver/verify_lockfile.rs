pub(super) mod cached_verdict;

use self::cached_verdict::{
    apply_cached_verdict,
    compute_verdict_hash,
    record_verdict,
};
use super::{
    Resolver,
    dispatch::extract_admitted_body,
    json_error,
    limits::{
        AdmittedResolve,
        CancelToken,
        ResolvePermit,
        reject_oversized_graph,
        request_timeout_response,
    },
    protocol::ResolveRequest,
    request_tarball_router,
    request_validation::{
        parse_request,
        reject_inline_url_auth,
        reject_invalid_lockfile_dependency_names,
        reject_invalid_registries,
        reject_off_allowlist_fetches,
    },
    streaming::StreamedResolveInputs,
    verdict_cache,
    wire::{
        TarballRouter,
        ndjson_single_frame,
        osv_violations_for_lockfile_until,
        verify_done_frame,
        violations_frame,
    },
};
use axum::{
    body::Bytes,
    http::StatusCode,
    response::Response,
};
use pnpm_config::Config as PacquetConfig;
use pnpm_lockfile::Lockfile;
use pnpm_lockfile_verification::{
    collect_resolution_policy_violations,
    collect_resolution_shape_violations,
    with_offline_check_cache_identities,
};
use pnpm_network::AuthHeaders;
use pnpm_package_manager::build_resolution_verifiers_with_artifacts;
use pnpm_resolving_npm_resolver::{
    InMemoryPackageMetaCache,
    ObservedDistStats,
    PackageMetaCache,
    VerificationArtifacts,
    observed_dist_stats_sink,
};
use pnpm_resolving_resolver_base::ResolutionVerifier;
use pnpr_osv::OsvIndex;
use pnpr_policy::Identity;
use pnpr_route::Footprint;
use std::sync::{
    Arc,
    Mutex,
};

/// Admit `POST /-/pnpr/v0/verify-lockfile` before buffering or parsing the
/// body so excess concurrent callers are shed before allocating 32 MiB bodies.
pub(crate) async fn serve_verify_lockfile_request(
    runtime: &Resolver,
    identity: Identity,
    request: axum::extract::Request,
) -> Response {
    let deadline = runtime.limits.deadline_for_request(&request);
    let admitted = match runtime.limits.admit(&identity) {
        Ok(admitted) => admitted,
        Err(response) => return response,
    };
    let body = match extract_admitted_body(request, deadline).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    handle_admitted_verify_lockfile(runtime, identity, body, deadline, admitted).await
}

/// Handle `POST /-/pnpr/v0/verify-lockfile`: verify the client's input
/// lockfile under the client's policy, returning only a terminal NDJSON
/// verdict frame. The client already knows the lockfile is fresh for
/// the current manifests, so this endpoint deliberately does not
/// resolve or echo the lockfile back.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "in-process entry point mirroring handle_resolve")
)]
pub(crate) async fn handle_verify_lockfile(
    runtime: &Resolver,
    identity: Identity,
    body: Bytes,
) -> Response {
    let deadline = runtime.limits.start_deadline();
    let admitted = match runtime.limits.admit(&identity) {
        Ok(admitted) => admitted,
        Err(response) => return response,
    };
    handle_admitted_verify_lockfile(runtime, identity, body, deadline, admitted).await
}

async fn handle_admitted_verify_lockfile(
    runtime: &Resolver,
    identity: Identity,
    body: Bytes,
    deadline: tokio::time::Instant,
    admitted: AdmittedResolve<'_>,
) -> Response {
    let request: ResolveRequest = match parse_request(&body) {
        Ok(request) => request,
        Err(response) => return response,
    };
    drop(body);

    if let Some(response) = reject_oversized_graph(&request, runtime.limits.max_npm_packages)
        .or_else(|| reject_invalid_registries(&request))
        .or_else(|| reject_inline_url_auth(&request))
        .or_else(|| reject_off_allowlist_fetches(&request, &runtime.route_context))
        .or_else(|| reject_invalid_lockfile_dependency_names(&request))
    {
        return response;
    }

    if request.lockfile.is_none() {
        return json_error(StatusCode::BAD_REQUEST, "`lockfile` is required");
    }

    if request.trust_lockfile {
        return verify_trusted_lockfile(runtime, request, deadline, admitted).await;
    }

    let config = match runtime.config_for(&request) {
        Ok(config) => config,
        Err(response) => return response,
    };
    let permit = match admitted.acquire(deadline).await {
        Ok(permit) => permit,
        Err(response) => return response,
    };
    verify_with_permit(runtime, &config, identity, request, permit, deadline).await
}

async fn verify_trusted_lockfile(
    runtime: &Resolver,
    request: ResolveRequest,
    deadline: tokio::time::Instant,
    admitted: AdmittedResolve<'_>,
) -> Response {
    let permit = match admitted.acquire(deadline).await {
        Ok(permit) => Arc::new(permit),
        Err(response) => return response,
    };
    let done = verify_done_frame(&request);
    let Some(raw_lockfile) = request.lockfile.as_ref() else {
        return json_error(StatusCode::BAD_REQUEST, "`lockfile` is required");
    };
    let shape_violations = collect_resolution_shape_violations(raw_lockfile);
    match scan_osv_until_deadline(
        runtime.osv_index.clone(),
        Arc::new(request.lockfile.expect("checked above")),
        Arc::clone(&permit),
        deadline,
    )
    .await
    {
        Ok(osv_violations) if shape_violations.is_empty() && osv_violations.is_empty() => {
            let response = within_verify_deadline(ndjson_single_frame(done), deadline);
            drop(permit);
            response
        }
        Ok(osv_violations) => {
            let rendered = render_violations(&shape_violations, osv_violations);
            let response =
                within_verify_deadline(ndjson_single_frame(violations_frame(&rendered)), deadline);
            drop(permit);
            response
        }
        Err(response) => response,
    }
}

fn within_verify_deadline(response: Response, deadline: tokio::time::Instant) -> Response {
    if tokio::time::Instant::now() < deadline { response } else { request_timeout_response() }
}

fn spawn_osv_violations_scan(
    osv_index: Arc<OsvIndex>,
    lockfile: Arc<Lockfile>,
    permit: Arc<ResolvePermit>,
    cancel: CancelToken,
) -> tokio::task::JoinHandle<Option<Vec<serde_json::Value>>> {
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        osv_violations_for_lockfile_until(&osv_index, &lockfile, &|| cancel.is_cancelled())
    })
}

async fn scan_osv_until_deadline(
    osv_index: Option<Arc<OsvIndex>>,
    lockfile: Arc<Lockfile>,
    permit: Arc<ResolvePermit>,
    deadline: tokio::time::Instant,
) -> Result<Vec<serde_json::Value>, Response> {
    if tokio::time::Instant::now() >= deadline {
        return Err(request_timeout_response());
    }
    let Some(osv_index) = osv_index else {
        return Ok(Vec::new());
    };
    let (cancel, _guard) = CancelToken::new(deadline);
    let mut scan = spawn_osv_violations_scan(osv_index, lockfile, permit, cancel.clone());
    tokio::select! {
        biased;
        () = tokio::time::sleep_until(deadline) => {
            cancel.cancel();
            Err(request_timeout_response())
        }
        joined = &mut scan => match joined {
            Ok(Some(violations)) => Ok(violations),
            Ok(None) => Err(request_timeout_response()),
            Err(err) => Err(json_error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string())),
        },
    }
}

async fn verify_with_permit(
    runtime: &Resolver,
    config: &PacquetConfig,
    identity: Identity,
    request: ResolveRequest,
    permit: ResolvePermit,
    deadline: tokio::time::Instant,
) -> Response {
    let Some(raw_lockfile) = request.lockfile.as_ref() else {
        return json_error(StatusCode::BAD_REQUEST, "`lockfile` is required");
    };
    let permit = Arc::new(permit);
    let footprint = Arc::new(Mutex::new(Footprint::default()));
    let request_auth = runtime.hooked_auth(&request, &identity, &footprint);
    let tarball_router = request_tarball_router(runtime, &identity, config);
    let outcome = verify_input_lockfile(
        runtime,
        &LockfileVerifyContext {
            config,
            identity: &identity,
            auth_headers: &request_auth,
            tarball_router: &tarball_router,
            footprint: &footprint,
            permit: &permit,
            deadline,
        },
        raw_lockfile,
    )
    .await;
    finish_verified_lockfile(&request, deadline, outcome)
}

struct LockfileVerifyContext<'a> {
    config: &'a PacquetConfig,
    identity: &'a Identity,
    auth_headers: &'a Arc<AuthHeaders>,
    tarball_router: &'a TarballRouter,
    footprint: &'a Mutex<Footprint>,
    permit: &'a Arc<ResolvePermit>,
    deadline: tokio::time::Instant,
}

fn finish_verified_lockfile(
    request: &ResolveRequest,
    deadline: tokio::time::Instant,
    outcome: Result<Option<ObservedDistStats>, VerifyFailure>,
) -> Response {
    match outcome {
        Ok(_) => within_verify_deadline(ndjson_single_frame(verify_done_frame(request)), deadline),
        Err(VerifyFailure::Internal(response)) => response,
        Err(VerifyFailure::Violations(violations)) => {
            within_verify_deadline(ndjson_single_frame(violations_frame(&violations)), deadline)
        }
    }
}

/// Verify the *input* lockfile under the client's policy before any package is
/// streamed ([pnpm/pnpm#12139](https://github.com/pnpm/pnpm/issues/12139)).
///
/// Offline resolution-shape invariants apply to every input lockfile, including
/// under `trustLockfile`. `trustLockfile` opts out of the online supply-chain
/// policy verifiers only; freshly-resolved entries are held to the active
/// policy by the resolver's pick-time gate.
pub(super) async fn verify_request_lockfile(
    runtime: &Resolver,
    identity: &Identity,
    inputs: &StreamedResolveInputs,
) -> Result<Option<ObservedDistStats>, Response> {
    let Some(input_lockfile) = inputs.request.lockfile.as_ref() else {
        return Ok(None);
    };
    if inputs.request.trust_lockfile {
        let shape_violations = collect_resolution_shape_violations(input_lockfile);
        if shape_violations.is_empty() {
            return Ok(None);
        }
        let rendered = render_violations(&shape_violations, Vec::new());
        return Err(within_verify_deadline(
            ndjson_single_frame(violations_frame(&rendered)),
            inputs.deadline,
        ));
    }
    match verify_input_lockfile(
        runtime,
        &LockfileVerifyContext {
            config: &inputs.config,
            identity,
            auth_headers: &inputs.request_auth,
            tarball_router: &inputs.tarball_router,
            footprint: &inputs.footprint,
            permit: &inputs.permit,
            deadline: inputs.deadline,
        },
        input_lockfile,
    )
    .await
    {
        Ok(stats) => Ok(stats),
        Err(VerifyFailure::Internal(response)) => Err(response),
        Err(VerifyFailure::Violations(violations)) => Err(within_verify_deadline(
            ndjson_single_frame(violations_frame(&violations)),
            inputs.deadline,
        )),
    }
}

/// Why [`verify_input_lockfile`] failed: either the lockfile violated
/// the client's policy (carry the rendered violations so the caller can
/// shape them for the client's protocol) or verification aborted with a
/// ready-made error or timeout response.
enum VerifyFailure {
    Violations(Vec<serde_json::Value>),
    Internal(Response),
}

async fn collect_policy_violations_until(
    lockfile: &Lockfile,
    verifiers: &[Arc<dyn ResolutionVerifier>],
    deadline: tokio::time::Instant,
) -> Result<Vec<pnpm_resolving_resolver_base::ResolutionPolicyViolation>, VerifyFailure> {
    let Ok(result) = tokio::time::timeout_at(
        deadline,
        collect_resolution_policy_violations(lockfile, verifiers, None),
    )
    .await
    else {
        return Err(VerifyFailure::Internal(request_timeout_response()));
    };
    // A transport failure verifying an entry (the upstream registry couldn't be
    // reached/authorized) is a gateway error, not a policy violation, surface
    // the registry's own (credential-redacted) message to the client.
    result.map_err(|message| VerifyFailure::Internal(json_error(StatusCode::BAD_GATEWAY, &message)))
}

/// Verify the client's input lockfile under the client's policy.
async fn verify_input_lockfile(
    runtime: &Resolver,
    context: &LockfileVerifyContext<'_>,
    raw_lockfile: &Lockfile,
) -> Result<Option<ObservedDistStats>, VerifyFailure> {
    reject_shape_violations(runtime, context, raw_lockfile).await?;

    let epoch = runtime.local_registry.verdict_epoch();
    let hash = compute_verdict_hash(context, raw_lockfile)?;
    let dist_stats = observed_dist_stats_sink();
    let verifiers = build_input_verifiers(
        runtime,
        context.config,
        context.auth_headers,
        context.tarball_router,
        &dist_stats,
    )?;
    let cache_verifiers = with_offline_check_cache_identities(&verifiers);
    if apply_cached_verdict(runtime, context, &hash, epoch.as_deref(), &cache_verifiers) {
        return Ok(None);
    }

    let violations =
        collect_policy_violations_until(raw_lockfile, &verifiers, context.deadline).await?;
    let lockfile = Arc::new(raw_lockfile.clone());
    let osv_violations = scan_osv_until_deadline(
        runtime.osv_index.clone(),
        lockfile,
        Arc::clone(context.permit),
        context.deadline,
    )
    .await
    .map_err(VerifyFailure::Internal)?;
    if violations.is_empty() && osv_violations.is_empty() {
        record_verdict(runtime, &hash, epoch.as_deref(), context.footprint, &cache_verifiers);
        return Ok(Some(dist_stats));
    }

    Err(VerifyFailure::Violations(render_violations(&violations, osv_violations)))
}

async fn reject_shape_violations(
    runtime: &Resolver,
    context: &LockfileVerifyContext<'_>,
    raw_lockfile: &Lockfile,
) -> Result<(), VerifyFailure> {
    let shape_violations = collect_resolution_shape_violations(raw_lockfile);
    if shape_violations.is_empty() {
        return Ok(());
    }
    let osv_violations = scan_osv_until_deadline(
        runtime.osv_index.clone(),
        Arc::new(raw_lockfile.clone()),
        Arc::clone(context.permit),
        context.deadline,
    )
    .await
    .map_err(VerifyFailure::Internal)?;
    Err(VerifyFailure::Violations(render_violations(&shape_violations, osv_violations)))
}

fn build_input_verifiers(
    runtime: &Resolver,
    config: &PacquetConfig,
    auth_headers: &Arc<AuthHeaders>,
    tarball_router: &TarballRouter,
    dist_stats: &ObservedDistStats,
) -> Result<Vec<Arc<dyn ResolutionVerifier>>, VerifyFailure> {
    let meta_cache = Arc::new(InMemoryPackageMetaCache::default());
    let artifacts = VerificationArtifacts {
        observed_stats: Some(Arc::clone(dist_stats)),
        canonical_fetches: None,
        lookups: None,
        published_tarball_mapper: Some(tarball_router.published_tarball_mapper()),
        reverse_routed_tarball_url: Some(tarball_router.reverse_routed_tarball_mapper()),
    };
    build_resolution_verifiers_with_artifacts(
        config,
        Arc::clone(&runtime.client),
        Some(meta_cache as Arc<dyn PackageMetaCache>),
        Some(Arc::clone(auth_headers)),
        artifacts,
    )
    .map_err(|err| {
        VerifyFailure::Internal(json_error(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()))
    })
}

fn render_violations(
    violations: &[pnpm_resolving_resolver_base::ResolutionPolicyViolation],
    osv_violations: Vec<serde_json::Value>,
) -> Vec<serde_json::Value> {
    let mut rendered: Vec<serde_json::Value> = violations
        .iter()
        .map(|violation| {
            serde_json::json!({
                "name": violation.name.to_string(),
                "version": violation.version,
                "code": violation.code,
                "reason": violation.reason,
            })
        })
        .collect();
    rendered.extend(osv_violations);
    rendered
}
