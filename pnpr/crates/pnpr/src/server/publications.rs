//! `GET /-/publications/{namespace}/{id-or-name}` and
//! `GET /-/publications/{namespace}?member=<ecosystem>:<name>@<version>`: the
//! publications of a hosted namespace.
//!
//! `-` names the default namespace of registries without a `namespace`. A caller sees
//! only the members it may read, and a publication with none answers 404, so
//! a publication never discloses a package.

use super::{
    AppState,
    authentication::{
        Action,
        AuthedCaller,
        authorize_package,
    },
    not_found,
    notes::{
        NoteRequest,
        note_text_response,
        read_note_body,
    },
    package_reads::{
        HostedGate,
        RegistrySource,
        hosted_gate,
    },
    private_no_cache,
};
use axum::{
    Json,
    extract::{
        Path,
        Query,
        State,
    },
    response::{
        IntoResponse,
        Response,
    },
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_registry::{
    Ecosystem,
    Resolved,
};
use pnpr_storage::database::{
    ArtifactMember,
    Note,
    NoteChange,
    Publication,
    SqlDatabase,
};
use serde::Deserialize;
use serde_json::{
    Value,
    json,
};
use std::sync::Arc;

/// The path segment naming the default namespace of registries without a `namespace`.
const DEFAULT_NAMESPACE: &str = "-";

pub(super) async fn serve_publication(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    Path((namespace, id_or_name)): Path<(String, String)>,
) -> Response {
    let namespace = namespace_of(&namespace);
    let database = state.inner.storage.sql_database();
    let found = database.publication(namespace, &id_or_name).await;
    private_no_cache(respond(&state, &identity, found))
}

#[derive(Deserialize)]
pub(super) struct MemberQuery {
    member: String,
}

pub(super) async fn serve_member_publication(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    Path(namespace): Path<String>,
    Query(query): Query<MemberQuery>,
) -> Response {
    let namespace = namespace_of(&namespace);
    let database = state.inner.storage.sql_database();
    let Some((name, version)) = parse_member(&query.member) else {
        return RegistryError::BadRequest {
            reason: "`member` must be <ecosystem>:<name>@<version>".to_string(),
        }
        .into_response();
    };
    // Only npm members carry the version they were published as.
    if name.ecosystem() != Ecosystem::Npm {
        return RegistryError::BadRequest {
            reason: "`member` looks up npm package versions only".to_string(),
        }
        .into_response();
    }
    // A package the caller may not read answers like one that does not
    // exist, whatever else its publication holds.
    let queried = ArtifactMember {
        ecosystem: name.ecosystem(),
        name: name.as_str().to_string(),
        version: version.to_string(),
        artifact: String::new(),
    };
    if !may_read(&state, &identity, namespace, &queried) {
        return private_no_cache(not_found());
    }
    let found = database.initial_publication(&name, namespace, version).await;
    private_no_cache(respond(&state, &identity, found))
}

fn namespace_of(segment: &str) -> &str {
    if segment == DEFAULT_NAMESPACE { "" } else { segment }
}

/// `npm:@scope/name@1.0.0` as the package and its version.
fn parse_member(member: &str) -> Option<(CanonicalPackageName, &str)> {
    let (ecosystem, package) = member.split_once(':')?;
    let ecosystem = Ecosystem::all().find(|known| known.as_str() == ecosystem)?;
    let at = package.get(1..)?.rfind('@')? + 1;
    let (name, version) = (&package[..at], &package[at + 1..]);
    let name = CanonicalPackageName::parse(name, ecosystem).ok()?;
    (!version.is_empty()).then_some((name, version))
}

fn respond(
    state: &AppState,
    identity: &Identity,
    found: Result<Option<Publication>, RegistryError>,
) -> Response {
    match found {
        Ok(Some(publication)) => match visible(state, identity, publication) {
            Some(publication) => Json(publication_json(&publication)).into_response(),
            None => not_found(),
        },
        Ok(None) => not_found(),
        Err(err) => err.into_response(),
    }
}

/// The publication with only the members `identity` may read, or `None` when
/// it may read none of them.
fn visible(
    state: &AppState,
    identity: &Identity,
    mut publication: Publication,
) -> Option<Publication> {
    let namespace = publication.namespace.clone();
    publication.members.retain(|member| may_read(state, identity, &namespace, member));
    (!publication.members.is_empty()).then_some(publication)
}

/// Whether a hosted registry of `namespace` and the member's ecosystem claims
/// the member's package and lets `identity` read it.
fn may_read(
    state: &AppState,
    identity: &Identity,
    namespace: &str,
    member: &ArtifactMember,
) -> bool {
    let routing = state.routing();
    routing.hosted
        .iter()
        .any(|(source, hosted)| {
            hosted.namespace == namespace
                && routing.registries.ecosystem(source) == Some(member.ecosystem)
                // The registry still claims the name: a package its
                // patterns no longer cover is not served there.
                && matches!(
                    routing.registries.resolve(source, member.ecosystem, &member.name),
                    Resolved::Concrete { registry, .. } if registry == source,
                )
                && matches!(
                    hosted_gate(state, identity, source, &member.name),
                    HostedGate::Allowed(allowed) if allowed == namespace,
                )
        })
}

fn publication_json(publication: &Publication) -> Value {
    Value::Object(publication_fields(publication))
}

/// The fields the `/-/publications/` routes serve for `publication`.
pub(super) fn publication_fields(publication: &Publication) -> serde_json::Map<String, Value> {
    let members: Vec<Value> = publication.members
        .iter()
        .map(|member| {
            json!({
                "ecosystem": member.ecosystem.as_str(),
                "name": member.name,
                "version": member.version,
                "artifact": member.artifact,
            })
        })
        .collect();
    serde_json::Map::from_iter([
        ("id".to_string(), json!(publication.id)),
        ("namespace".to_string(), json!(publication.namespace)),
        ("name".to_string(), json!(publication.name)),
        ("publisher".to_string(), json!(publication.publisher)),
        ("committedAt".to_string(), json!(publication.committed_at)),
        ("members".to_string(), Value::Array(members)),
    ])
}

/// Whether `identity` may read every member of `publication`.
pub(super) fn reads_every_member(
    state: &AppState,
    identity: &Identity,
    publication: &Publication,
) -> bool {
    publication.members
        .iter()
        .all(|member| may_read(state, identity, &publication.namespace, member))
}

/// Whether anyone, signed in or not, may read `name` through the hosted
/// registry `source` the request was authorized against. Another registry
/// of the same namespace that admits anonymous reads does not make it public.
pub(super) fn anonymously_readable(
    state: &AppState,
    source: &str,
    name: &CanonicalPackageName,
) -> bool {
    matches!(
        hosted_gate(state, &Identity::Anonymous, source, name.as_str()),
        HostedGate::Allowed(_),
    )
}

/// The note of `publication` as a version's response references it: linked
/// when the publication has a note, or was published with one, and
/// `identity` may read every member; withheld when it has one the caller may
/// not read.
pub(super) async fn readable_publication_note(
    state: &AppState,
    identity: &Identity,
    database: &Arc<SqlDatabase>,
    publication: Publication,
) -> Result<PublicationNoteLink, RegistryError> {
    let note = database.publication_note(&publication.namespace, publication.id).await?;
    // A note added after publishing and then deleted names nothing.
    let note = note.filter(|note| note.text.is_some() || note.initial_digest.is_some());
    let Some(note) = note else {
        return Ok(PublicationNoteLink { link: None, withheld: false });
    };
    if !reads_every_member(state, identity, &publication) {
        return Ok(PublicationNoteLink { link: None, withheld: true });
    }
    let public = reads_every_member(state, &Identity::Anonymous, &publication);
    let readable = ReadablePublicationNote { publication, note, public };
    Ok(PublicationNoteLink { link: Some(readable.into()), withheld: false })
}

/// What a response may say about a publication's note.
#[derive(Clone)]
pub(super) struct PublicationNoteLink {
    /// The link to the note, when there is one the caller may read.
    pub(super) link: Option<super::notes::PublicationLink>,
    /// The publication has a note the caller may not read, so a response
    /// without the link is not what every caller gets.
    pub(super) withheld: bool,
}

/// A publication note the caller may read.
pub(super) struct ReadablePublicationNote {
    pub(super) publication: Publication,
    pub(super) note: Note,
    /// Whether anyone may read every member.
    pub(super) public: bool,
}

impl From<ReadablePublicationNote> for super::notes::PublicationLink {
    fn from(readable: ReadablePublicationNote) -> Self {
        Self {
            namespace: readable.publication.namespace,
            id: readable.publication.id,
            name: readable.publication.name,
            initial_digest: readable.note.initial_digest,
            public: readable.public,
        }
    }
}

/// `GET|PUT|DELETE /-/publications/{namespace}/{id-or-name}/notes`. Reading needs
/// read access to every member, writing the `annotate` rule of every member.
pub(super) async fn serve_publication_note(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    Path((namespace, id_or_name)): Path<(String, String)>,
    method: axum::http::Method,
    body: axum::body::Bytes,
) -> Response {
    let request = match read_note_body(&method, &body) {
        Ok(request) => request,
        Err(response) => return response,
    };
    let database = Arc::clone(state.inner.storage.sql_database());
    let publication = match database.publication(namespace_of(&namespace), &id_or_name).await {
        Ok(Some(publication)) if reads_every_member(&state, &identity, &publication) => publication,
        Ok(_) => return not_found(),
        Err(err) => return err.into_response(),
    };
    let result = match request {
        NoteRequest::Read => read_publication_note(&state, &database, &publication).await,
        NoteRequest::Write(text) => {
            change_publication_note(&state, &identity, &database, &publication, Some(text)).await
        }
        NoteRequest::Delete => {
            change_publication_note(&state, &identity, &database, &publication, None).await
        }
    };
    result.unwrap_or_else(IntoResponse::into_response)
}

async fn read_publication_note(
    state: &AppState,
    database: &Arc<SqlDatabase>,
    publication: &Publication,
) -> Result<Response, RegistryError> {
    let note = database.publication_note(&publication.namespace, publication.id).await?;
    let public = reads_every_member(state, &Identity::Anonymous, publication);
    let mut response = match &note {
        Some(note) if note.text.is_some() => note_text_response(note, public),
        _ => not_found(),
    };
    if let Some(digest) = note.as_ref().and_then(|note| note.initial_digest.as_deref())
        && let Ok(value) = axum::http::HeaderValue::from_str(digest)
    {
        response.headers_mut().insert("pnpr-note-initial-digest", value);
    }
    Ok(response)
}

async fn change_publication_note(
    state: &AppState,
    identity: &Identity,
    database: &Arc<SqlDatabase>,
    publication: &Publication,
    text: Option<String>,
) -> Result<Response, RegistryError> {
    for member in &publication.members {
        authorize_member_annotate(state, identity, &publication.namespace, member).await?;
    }
    let principal = identity
        .user_id()
        .unwrap_or("-")
        .to_string();
    let change = NoteChange { text, principal };
    if !database.set_publication_note(&publication.namespace, publication.id, change).await? {
        return Err(RegistryError::NotFound);
    }
    let actor = crate::audit::Actor::of(identity);
    crate::audit!(
        actor,
        "publication.note_change",
        namespace = %publication.namespace,
        publication = publication.id,
        "publication note changed",
    );
    Ok(axum::http::StatusCode::NO_CONTENT.into_response())
}

/// Check the `annotate` rule of the hosted registry of `namespace` that serves
/// the member's package: one of its ecosystem whose patterns claim it.
async fn authorize_member_annotate(
    state: &AppState,
    identity: &Identity,
    namespace: &str,
    member: &ArtifactMember,
) -> Result<(), RegistryError> {
    let routing = state.routing();
    let source = routing.hosted
        .iter()
        .find_map(|(source, hosted)| {
            (hosted.namespace == namespace
                && routing.registries.ecosystem(source) == Some(member.ecosystem)
                && matches!(
                    routing.registries.resolve(source, member.ecosystem, &member.name),
                    Resolved::Concrete { registry, .. } if registry == source,
                ))
            .then(|| source.clone())
        });
    let Some(source) = source else { return Err(RegistryError::NotFound) };
    let hosted = RegistrySource::Hosted(source);
    authorize_package(state, identity, &hosted, &member.name, Action::Annotate, Some(namespace))
        .await
}
