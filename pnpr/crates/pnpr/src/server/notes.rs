//! Release notes of hosted npm package versions:
//!
//! - `GET|PUT|DELETE {base}/{name}/{version}/notes`; one version's note.
//!   `GET` also takes a dist-tag.
//! - `GET {base}/{name}/-/notes`, the notes of every version, newest first.
//!
//! A version note has the access rules of its package: reading it needs read
//! access, writing it the package's `publish` rule. A version's publication
//! note is referenced only when the caller may read every member of the
//! publication.

pub(super) use listing::serve_package_notes;
pub(super) use responses::{
    NoteRequest,
    PublicationLink,
    note_text_response,
    read_note_body,
};

mod listing;
mod responses;

use super::{
    AppState,
    WriteTarget,
    authentication::{
        Action,
        authorize_package,
    },
    not_found,
    package_reads::RegistrySource,
    publications::{
        PublicationNoteLink,
        readable_publication_note,
    },
    resolve_write_target,
};
use axum::response::{
    IntoResponse,
    Response,
};
use pnpr_error::RegistryError;
use pnpr_package_name::{
    CanonicalPackageName,
    Ecosystem,
};
use pnpr_policy::Identity;
use pnpr_storage::database::{
    NoteChange,
    SqlDatabase,
};
use responses::version_note_response;
use std::sync::Arc;

/// The hosted package a notes request addresses, once the caller may reach
/// it.
struct NotesTarget {
    database: Arc<SqlDatabase>,
    name: CanonicalPackageName,
    target: WriteTarget,
}

/// Resolve the hosted package and check that the caller may read it, or for a
/// write, publish it. A package that routes to an upstream has no notes.
async fn notes_target(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    raw_name: &str,
    writes: bool,
) -> Result<NotesTarget, Response> {
    let database = Arc::clone(state.inner.storage.sql_database());
    let name = CanonicalPackageName::parse(raw_name, Ecosystem::Npm).map_err(|_| not_found())?;
    let target = match resolve_write_target(state, identity, registry, &name) {
        Ok(target) => target,
        Err(RegistryError::BadRequest { .. }) => return Err(not_found()),
        Err(err) => return Err(err.into_response()),
    };
    if writes {
        let source = RegistrySource::Hosted(target.source.clone());
        authorize_package(
            state,
            identity,
            &source,
            name.as_str(),
            Action::Annotate,
            Some(&target.namespace),
        )
        .await
        .map_err(IntoResponse::into_response)?;
    }
    Ok(NotesTarget { database, name, target })
}

/// `{base}/{name}/{version}/notes`.
pub(super) async fn serve_version_note(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    (raw_name, version): (&str, &str),
    request: NoteRequest,
) -> Response {
    let writes = !matches!(request, NoteRequest::Read);
    let notes = match notes_target(state, identity, registry, raw_name, writes).await {
        Ok(notes) => notes,
        Err(response) => return response,
    };
    let result = match request {
        NoteRequest::Read => read_version_note(state, identity, &notes, version).await,
        NoteRequest::Write(text) => write_version_note(identity, &notes, version, Some(text)).await,
        NoteRequest::Delete => write_version_note(identity, &notes, version, None).await,
    };
    result.unwrap_or_else(IntoResponse::into_response)
}

async fn read_version_note(
    state: &AppState,
    identity: &Identity,
    notes: &NotesTarget,
    version_or_tag: &str,
) -> Result<Response, RegistryError> {
    let version = resolve_tag(state, notes, version_or_tag).await?;
    let NotesTarget { database, name, target } = notes;
    // A removed version keeps its note and publication on record, but no
    // longer serves them.
    if !database.has_version(name, &target.namespace, &version).await? {
        return Err(RegistryError::NotFound);
    }
    let note = database.version_note(name, &target.namespace, &version).await?;
    let publication = database.initial_publication(name, &target.namespace, &version).await?;
    let access = match publication {
        Some(publication) => {
            readable_publication_note(state, identity, database, publication).await?
        }
        None => PublicationNoteLink { link: None, withheld: false },
    };
    let link = access.link;
    // A response that leaves out a note the caller may not read differs from
    // what another caller gets, so no shared cache may keep it.
    let public =
        !access.withheld && super::publications::anonymously_readable(state, &target.source, name);
    Ok(version_note_response(
        note.as_ref(),
        link.as_ref(),
        public,
        &state.inner.config.http.public_url(),
    ))
}

/// The version a dist-tag names, or `version_or_tag` itself. A stored
/// version wins over a dist-tag of the same spelling; a tag such as `v1.2.3`
/// parses as semver but still names whatever version it points at.
async fn resolve_tag(
    state: &AppState,
    notes: &NotesTarget,
    version_or_tag: &str,
) -> Result<String, RegistryError> {
    if notes.database.has_version(&notes.name, &notes.target.namespace, version_or_tag).await? {
        return Ok(version_or_tag.to_string());
    }
    let storage = state.inner.storage.for_hosted(&notes.target.namespace, Ecosystem::Npm);
    let Some(view) = storage.read_hosted_package_view(&notes.name).await? else {
        return Err(RegistryError::NotFound);
    };
    let document: serde_json::Value = serde_json::from_slice(&view.bytes)?;
    let tagged = document
        .get("dist-tags")
        .and_then(|tags| tags.get(version_or_tag));
    Ok(tagged
        .and_then(serde_json::Value::as_str)
        .unwrap_or(version_or_tag)
        .to_string())
}

async fn write_version_note(
    identity: &Identity,
    notes: &NotesTarget,
    version: &str,
    text: Option<String>,
) -> Result<Response, RegistryError> {
    let principal = identity
        .user_id()
        .unwrap_or("-")
        .to_string();
    let deleted = text.is_none();
    let change = NoteChange { text, principal };
    let NotesTarget { database, name, target } = notes;
    if !database.set_version_note(name, &target.namespace, version, change).await? {
        return Err(RegistryError::NotFound);
    }
    let actor = crate::audit::Actor::of(identity);
    let action = if deleted { "package.note_delete" } else { "package.note_set" };
    crate::audit!(
        actor,
        action,
        package = %name.as_str(),
        version = %version,
        registry = %target.source,
        "package version note changed",
    );
    Ok(axum::http::StatusCode::NO_CONTENT.into_response())
}
