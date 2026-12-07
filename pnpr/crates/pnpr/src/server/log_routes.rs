//! The transparency log of a hosted registry's release records,
//! `<base>/-/log/`, and a record's evidence,
//! `<base>/<name>/<version>+r<revision>/evidence`
//! ([release records](https://github.com/pnpm/rfcs/blob/92d2b281af321ecf8f1e5fea63f698716ba4e9e7/pnpr/text/0000-release-records.md#client-protocol)).
//!
//! A registry address serves the log of the one hosted namespace it
//! reaches. Its checkpoint and hash tiles are read by anyone who may read a
//! package of that namespace, for consistency checks. Its entry bundles
//! name every logged package, so only a caller who may read every package
//! the log holds gets them; anyone else gets the same not-found for every
//! bundle, whatever it holds. A record's reader gets the record's own entry,
//! by its index, with its inclusion proof, in the record's evidence, beside
//! the registry's statements about the record.

use super::{
    AppState,
    AuthedCaller,
    Ecosystem,
    Identity,
    RegistrySource,
    Response,
    StatusCode,
    TargetRegistry,
    addressed_registry,
    caller_scoped,
    hosted_read_namespace,
    not_found,
    private_no_cache,
    resolve_registry_source,
};
use axum::{
    body::Body,
    extract::{
        Path,
        State,
    },
    http::{
        HeaderValue,
        header,
    },
    response::IntoResponse,
};
use base64::{
    Engine as _,
    engine::general_purpose::STANDARD,
};
use pnpm_release_record::{
    AcceptancePredicate,
    Envelope,
    PredicateType,
    PrincipalKind,
    PublicationPredicate,
    Statement,
    StoredRecord,
    Workload,
};
use pnpm_transparency_log::TilePath;
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::transparency_log::{
    InclusionProof,
    LogId,
};
use serde_json::json;
use std::time::Duration;

mod readers;
use readers::LogReaders;

/// How long a read of a record's evidence waits for the record's entry to
/// be integrated before it answers that the proof is pending.
const PROOF_WAIT: Duration = Duration::from_secs(5);

/// The path of a log resource, beside the addressed registry's name.
#[derive(serde::Deserialize)]
pub(super) struct LogPath {
    resource: String,
}

/// `GET <base>/-/log/{*resource}`: the log's `checkpoint`, a hash tile
/// `tile/<L>/<N>[.p/<W>]`, or an entry bundle `tile/entries/<N>[.p/<W>]`.
pub(super) async fn get_log_resource(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    TargetRegistry(registry): TargetRegistry,
    Path(LogPath { resource }): Path<LogPath>,
) -> Response {
    let Some(log) = registry_log(&state, registry.as_deref()) else { return not_found() };
    // A server whose router was built outside a runtime recovers its logs
    // at its first read of one.
    super::release_record_logs::integrate_sequenced_logs(&state);
    let readers = LogReaders::of(&state, &log, &identity);
    let anyone = LogReaders::of(&state, &log, &Identity::Anonymous);
    if !readers.may_read_some {
        return private_no_cache(not_found());
    }
    let (response, public) = if resource == "checkpoint" {
        (serve_checkpoint(&state, &log).await, anyone.may_read_some)
    } else {
        match resource.parse::<TilePath>() {
            Ok(TilePath::Entries { .. }) if !readers.may_read_all => (not_found(), false),
            Ok(TilePath::Entries { index, width }) => {
                (serve_entry_bundle(&state, &log, index, width).await, anyone.may_read_all)
            }
            Ok(path) => (serve_tile(&state, &log, path).await, anyone.may_read_some),
            Err(_) => (not_found(), false),
        }
    };
    // A named registry's responses are always caller-scoped.
    if public && registry.is_none() { response } else { private_no_cache(response) }
}

async fn serve_entry_bundle(state: &AppState, log: &LogId, index: u64, width: u32) -> Response {
    match readers::log_still_claimed(state, log, index, width).await {
        Ok(true) => serve_tile(state, log, TilePath::Entries { index, width }).await,
        Ok(false) => private_no_cache(not_found()),
        Err(error) => error.into_response(),
    }
}

async fn serve_checkpoint(state: &AppState, log: &LogId) -> Response {
    match state.inner.storage.log_checkpoint(log).await {
        Ok(Some(checkpoint)) => {
            let mut response = bytes_response(checkpoint.note, "text/plain; charset=utf-8");
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            response
        }
        Ok(None) => not_found(),
        Err(err) => err.into_response(),
    }
}

/// A tile never changes once written, under its full or partial path.
async fn serve_tile(state: &AppState, log: &LogId, path: TilePath) -> Response {
    match state.inner.storage.log_tile(log, path).await {
        Ok(Some(tile)) => {
            let mut response = bytes_response(tile, "application/octet-stream");
            response
                .headers_mut()
                .insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=31536000, immutable"),
                );
            response
        }
        Ok(None) => not_found(),
        Err(err) => err.into_response(),
    }
}

fn bytes_response(body: Vec<u8>, content_type: &'static str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .expect("static-shape response always builds")
}

/// The log a registry address serves: the npm log of the one hosted
/// namespace the addressed registry reaches. A registry that reaches
/// none, or several, has no log.
fn registry_log(state: &AppState, registry: Option<&str>) -> Option<LogId> {
    let target = addressed_registry(state, registry, Ecosystem::Npm)?;
    let routing = state.routing();
    let mut namespaces = routing.registries
        .sources(&target, Ecosystem::Npm)
        .into_iter()
        .filter_map(|source| routing.hosted.get(source))
        .map(|hosted| hosted.namespace.as_str());
    let namespace = namespaces.next()?;
    if namespaces.any(|other| other != namespace) {
        return None;
    }
    state.inner.config.release_records.log_signing_key.as_ref()?;
    Some(LogId { namespace: namespace.to_string(), ecosystem: Ecosystem::Npm })
}

/// `GET <base>/<name>/<version>+r<revision>/evidence`: the record's digest
/// and the inclusion proof of its log entry, with the registry's statements
/// and the publisher's Sigstore bundle. It is read as the record is, and changes with every newer
/// checkpoint, so it is revalidated on every use.
pub(super) async fn serve_record_evidence(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    raw_name: &str,
    address: &str,
) -> Response {
    let response = record_evidence(state, identity, registry, raw_name, address).await;
    caller_scoped(state, Ecosystem::Npm, registry, Some(raw_name), response)
}

async fn record_evidence(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    raw_name: &str,
    address: &str,
) -> Response {
    let logged = match logged_record(state, identity, registry, raw_name, address).await {
        Ok(logged) => logged,
        Err(response) => return response,
    };
    let log = LogId { namespace: logged.namespace.clone(), ecosystem: Ecosystem::Npm };
    let inclusion = match wait_for_inclusion(state, &log, logged.index).await {
        Ok(Some(inclusion)) => inclusion,
        Ok(None) => return proof_pending(),
        Err(err) => return err.into_response(),
    };
    let statements = match registry_statements(state, &logged, identity).await {
        Ok(Some(statements)) => statements,
        // The record's log entry was read, and the record was not: either
        // its version was removed meanwhile, or a replica has not caught up
        // yet. A retry reads both again and answers for what holds then.
        Ok(None) => return retry_later("the record's metadata is changing; retry"),
        Err(err) => return err.into_response(),
    };
    match sigstore_bundle(state, &logged.namespace, &logged.name, &logged.version).await {
        Ok(sigstore) => evidence_response(&logged.digest, &inclusion, &statements, sigstore),
        Err(err) => err.into_response(),
    }
}

/// The statements the registry signs about a logged record: that it
/// accepted the record under its profile, and how the version was published.
/// Each is signed when it is read, from the record the metadata store
/// accepted and the publication that introduced it, with the current
/// statement key. Ed25519 signatures are deterministic, so the same key signs
/// the same envelope every time, and a new key re-signs every statement.
/// `None` when the record cannot be read although its log entry was: its
/// version was removed meanwhile, or the read came from a replica behind
/// the one the entry came from.
async fn registry_statements(
    state: &AppState,
    logged: &LoggedRecord,
    identity: &Identity,
) -> pnpr_error::Result<Option<Vec<Envelope>>> {
    let Some(key) = state.inner.config.release_records.statement_signing_key.as_ref() else {
        return Ok(Some(Vec::new()));
    };
    let bytes = super::hosted_storage(state, Some(&logged.namespace))
        .read_release_record(&logged.name, &logged.version, 0)
        .await?;
    let Some(bytes) = bytes else { return Ok(None) };
    let invalid = |err: &dyn std::fmt::Display| pnpr_error::RegistryError::Internal {
        reason: format!("the accepted release record cannot be stated: {err}"),
    };
    let record = StoredRecord::parse(bytes).map_err(|err| invalid(&err))?;
    if record.digest().to_string() != logged.digest {
        return Err(invalid(&"its bytes are not the ones its log entry names"));
    }
    let predicate = AcceptancePredicate { interpretation: record.key().profile.clone() };
    let predicate = serde_json::to_value(predicate)?;
    let acceptance = Statement::about(&record, PredicateType::Acceptance, predicate)
        .map_err(|err| invalid(&err))?;
    let mut statements = vec![acceptance.sign(&[key])];
    if let Some(publication) = publication_statement(state, logged, identity, &record, key).await? {
        statements.push(publication);
    }
    Ok(Some(statements))
}

/// The publication statement the registry signs about a logged record: the
/// record's introducing publication and how its principal authenticated. A
/// publication recorded before that evidence existed gets no statement, so
/// its evidence carries the acceptance alone. `Ok(None)` for the same reason
/// when the version has no introducing publication.
async fn publication_statement(
    state: &AppState,
    logged: &LoggedRecord,
    identity: &Identity,
    record: &StoredRecord,
    key: &pnpm_transparency_log::NoteSigner,
) -> pnpr_error::Result<Option<Envelope>> {
    let database = state.inner.storage.sql_database();
    let Some(publication) =
        database.initial_publication(&logged.name, &logged.namespace, &logged.version).await?
    else {
        return Ok(None);
    };
    // The statement names every member of the introducing publication, so a
    // caller who may not read one of them gets no publication statement at
    // all, rather than a statement that names what it may not read.
    let namespace = publication.namespace.clone();
    if !publication.members
        .iter()
        .all(|member| super::publications::may_read(state, identity, &namespace, member))
    {
        return Ok(None);
    }
    let Some(predicate) = publication_predicate(&publication)? else {
        return Ok(None);
    };
    let invalid = |err: &dyn std::fmt::Display| pnpr_error::RegistryError::Internal {
        reason: format!("the record's publication cannot be stated: {err}"),
    };
    let predicate = serde_json::to_value(predicate)?;
    let statement = Statement::about(record, PredicateType::Publication, predicate)
        .map_err(|err| invalid(&err))?;
    Ok(Some(statement.sign(&[key])))
}

/// The publication predicate of `publication`: how its principal
/// authenticated, and the publication record's own fields, flattened in.
/// `Ok(None)` when the publication recorded no evidence, as one recorded
/// before it existed does not.
fn publication_predicate(
    publication: &pnpr_storage::database::Publication,
) -> pnpr_error::Result<Option<PublicationPredicate>> {
    let Some(evidence) = &publication.evidence else {
        return Ok(None);
    };
    let Some(principal_kind) = PrincipalKind::from_spelling(&evidence.principal_kind) else {
        return Ok(None);
    };
    let workload: Option<Workload> = evidence.workload
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?;
    Ok(Some(PublicationPredicate {
        principal_kind,
        workload,
        staged: evidence.staged,
        approver: evidence.approver.clone(),
        publication: publication_fields(publication),
    }))
}

/// The fields of the introducing publication record, as the `/-/publications/`
/// routes serve them.
fn publication_fields(
    publication: &pnpr_storage::database::Publication,
) -> serde_json::Map<String, serde_json::Value> {
    let mut fields = serde_json::Map::new();
    fields.insert("id".into(), serde_json::json!(publication.id));
    fields.insert("namespace".into(), serde_json::json!(publication.namespace));
    if let Some(name) = &publication.name {
        fields.insert("name".into(), serde_json::json!(name));
    }
    if let Some(publisher) = &publication.publisher {
        fields.insert("publisher".into(), serde_json::json!(publisher));
    }
    fields.insert("committedAt".into(), serde_json::json!(publication.committed_at));
    let members: Vec<serde_json::Value> = publication.members
        .iter()
        .map(|member| {
            serde_json::json!({
                "ecosystem": member.ecosystem.as_str(),
                "name": member.name,
                "version": member.version,
                "artifact": member.artifact,
            })
        })
        .collect();
    fields.insert("members".into(), serde_json::Value::Array(members));
    fields
}

/// A logged release record of a hosted version.
struct LoggedRecord {
    namespace: String,
    name: CanonicalPackageName,
    version: String,
    /// The index of its log entry.
    index: u64,
    digest: String,
}

/// The logged record `address` names, read as the record is, or the
/// response that ends the request.
async fn logged_record(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    raw_name: &str,
    address: &str,
) -> Result<LoggedRecord, Response> {
    let (version, Some(0)) = super::split_packuments::record_address(address) else {
        return Err(not_found());
    };
    let name = CanonicalPackageName::parse(raw_name, Ecosystem::Npm).map_err(|_| not_found())?;
    let target = addressed_registry(state, registry, Ecosystem::Npm).ok_or_else(not_found)?;
    let RegistrySource::Hosted(source) = resolve_registry_source(state, &target, name.as_str())
    else {
        return Err(not_found());
    };
    let namespace = hosted_read_namespace(state, identity, &source, name.as_str())
        .map_err(IntoResponse::into_response)?;
    if super::ensure_osv_allowed(state, &name, version).is_err() {
        return Err(not_found());
    }
    if state.inner.config.release_records.log_signing_key.is_none() {
        return Err(not_found());
    }
    let database = state.inner.storage.sql_database();
    let entry = database.release_record_entry(&name, &namespace, version).await;
    let (index, digest) = entry.map_err(IntoResponse::into_response)?.ok_or_else(not_found)?;
    Ok(LoggedRecord { namespace, name, version: version.to_string(), index, digest })
}

/// The inclusion proof of entry `index`, waiting a bounded time for an
/// integration to cover it.
async fn wait_for_inclusion(
    state: &AppState,
    log: &LogId,
    index: u64,
) -> pnpr_error::Result<Option<InclusionProof>> {
    let deadline = tokio::time::Instant::now() + PROOF_WAIT;
    let mut asked = false;
    loop {
        if let Some(inclusion) = state.inner.storage.log_inclusion(log, index).await? {
            return Ok(Some(inclusion));
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(None);
        }
        if !asked {
            super::release_record_logs::integrate_in_background(state, log.clone());
            asked = true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The record's proof is not available yet: the client retries, and never
/// reads the record as missing or unverified.
fn proof_pending() -> Response {
    retry_later("the record's inclusion proof is pending; retry")
}

/// A `503` the client retries after a second.
fn retry_later(reason: &'static str) -> Response {
    let mut response = pnpr_error::json_error(StatusCode::SERVICE_UNAVAILABLE, reason, None);
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    response
}

/// The Sigstore bundle published with `version`, as it was published.
async fn sigstore_bundle(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
    version: &str,
) -> pnpr_error::Result<Option<serde_json::Value>> {
    let filename = name.sigstore_name_for_version(version);
    let Some((body, _)) =
        super::hosted_storage(state, Some(namespace)).open_hosted_blob(name, &filename).await?
    else {
        return Ok(None);
    };
    let bytes = axum::body::to_bytes(body, 16 * 1024 * 1024).await
        .map_err(std::io::Error::other)
        .map_err(pnpr_error::RegistryError::Io)?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn evidence_response(
    digest: &str,
    inclusion: &InclusionProof,
    statements: &[Envelope],
    sigstore: Option<serde_json::Value>,
) -> Response {
    let proof: Vec<String> = inclusion.proof
        .iter()
        .map(|hash| STANDARD.encode(hash.0))
        .collect();
    let body = json!({
        "record": digest,
        "inclusion": {
            "checkpoint": String::from_utf8_lossy(&inclusion.checkpoint.note),
            "index": inclusion.index,
            "proof": proof,
        },
        "statements": statements,
        "sigstore": sigstore.into_iter().collect::<Vec<_>>(),
    });
    let mut response = (StatusCode::OK, axum::Json(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}
