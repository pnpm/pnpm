use super::{
    super::{
        AppState,
        TargetRegistry,
        authentication::{
            Action,
            AuthedCaller,
            Ownership,
            authorize_package,
            authorize_with_ownership,
        },
        not_found,
        package_reads::RegistrySource,
        private_no_cache,
        request_access::require_admin,
        resolve_write_target_for,
    },
    ECOSYSTEM,
};
use axum::{
    Json,
    extract::{
        Path,
        State,
    },
    http::StatusCode,
    response::{
        IntoResponse,
        Response,
    },
};
use pnpr_error::RegistryError;
use pnpr_package_name::{
    CanonicalPackageName,
    is_safe_path_segment,
};
use pnpr_policy::Identity;
use pnpr_pypi::{
    ProjectDocument,
    Yanked,
};
use pnpr_storage::{
    DOCUMENT_WRITE_RETRIES,
    DocumentUpdate,
};
use serde::Deserialize;
use std::collections::HashMap;

pub(super) const MAX_YANK_BODY_BYTES: usize = 8 * 1024;
const MAX_YANK_REASON_BYTES: usize = 1024;

enum FileChange {
    SetYanked(Yanked),
    Delete,
}

impl FileChange {
    fn deletes(&self) -> bool {
        match self {
            Self::SetYanked(_) => false,
            Self::Delete => true,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct YankRequest {
    reason: Option<String>,
}

pub(super) async fn yank(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    TargetRegistry(registry): TargetRegistry,
    Path(params): Path<HashMap<String, String>>,
    Json(request): Json<YankRequest>,
) -> Response {
    if request.reason
        .as_ref()
        .is_some_and(|reason| reason.len() > MAX_YANK_REASON_BYTES)
    {
        return private_no_cache(
            super::bad_request(format!("yank reason exceeds {MAX_YANK_REASON_BYTES} bytes"))
                .into_response(),
        );
    }
    change_file(
        &state,
        &identity,
        registry.as_deref(),
        &params,
        FileChange::SetYanked(
            request.reason
                .filter(|reason| !reason.is_empty())
                .map(Yanked::Reason)
                .unwrap_or(Yanked::Flag(true)),
        ),
    )
    .await
}

pub(super) async fn unyank(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    TargetRegistry(registry): TargetRegistry,
    Path(params): Path<HashMap<String, String>>,
) -> Response {
    change_file(
        &state,
        &identity,
        registry.as_deref(),
        &params,
        FileChange::SetYanked(Yanked::Flag(false)),
    )
    .await
}

pub(super) async fn delete_file(
    State(state): State<AppState>,
    AuthedCaller(identity): AuthedCaller,
    TargetRegistry(registry): TargetRegistry,
    Path(params): Path<HashMap<String, String>>,
) -> Response {
    change_file(&state, &identity, registry.as_deref(), &params, FileChange::Delete).await
}

async fn change_file(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    params: &HashMap<String, String>,
    change: FileChange,
) -> Response {
    private_no_cache(match update_file(state, identity, registry, params, change).await {
        Ok(DocumentUpdate::Written) => StatusCode::OK.into_response(),
        Ok(DocumentUpdate::NotFound) => not_found(),
        Err(err) => err.into_response(),
    })
}

async fn update_file(
    state: &AppState,
    identity: &Identity,
    registry: Option<&str>,
    params: &HashMap<String, String>,
    change: FileChange,
) -> Result<DocumentUpdate, RegistryError> {
    let project = params.get("project").ok_or(RegistryError::NotFound)?;
    let filename = params
        .get("filename")
        .filter(|name| is_safe_path_segment(name))
        .ok_or(RegistryError::NotFound)?;
    let key = CanonicalPackageName::parse(project, ECOSYSTEM)?;
    let deletes = change.deletes();
    if deletes {
        require_admin(state, identity, "delete", format!("Python file {filename:?}"))?;
    }
    let target = resolve_write_target_for(state, identity, registry, ECOSYSTEM, &key)?;
    let _guard = state.inner.locks.packages.lock(key.as_str()).await;
    let hosted = RegistrySource::Hosted(target.source);
    let mut authorized = deletes;
    let outcome = state.inner.storage
        .for_hosted(&target.namespace, ECOSYSTEM)
        .update_hosted_document_with_retry(&key, DOCUMENT_WRITE_RETRIES, None, |existing| {
            let Some(bytes) = existing else { return Ok(None) };
            let document = ProjectDocument::parse(bytes)?;
            if !deletes {
                authorize_project_yank(state, identity, &hosted, (&key, &document))?;
                authorized = true;
            }
            update_document(document, &key, filename, &change)
        })
        .await?;
    if !authorized {
        authorize_package(
            state,
            identity,
            &hosted,
            key.as_str(),
            Action::Annotate,
            Some(target.namespace.as_str()),
        )
        .await?;
    }
    Ok(outcome)
}

fn authorize_project_yank(
    state: &AppState,
    identity: &Identity,
    hosted: &RegistrySource,
    (key, document): (&CanonicalPackageName, &ProjectDocument),
) -> Result<(), RegistryError> {
    let ownership = Ownership::Owners(&document.owners);
    authorize_with_ownership(state, identity, hosted, (key.as_str(), &ownership), Action::Annotate)
}

fn update_document(
    mut document: ProjectDocument,
    key: &CanonicalPackageName,
    filename: &str,
    change: &FileChange,
) -> Result<Option<Vec<u8>>, RegistryError> {
    if document.format_version > pnpr_pypi::PROJECT_DOCUMENT_FORMAT_VERSION {
        return Err(RegistryError::DocumentFormatTooNew {
            document: key.as_str().to_string(),
            format_version: document.format_version,
            supported_version: pnpr_pypi::PROJECT_DOCUMENT_FORMAT_VERSION,
        });
    }
    let Some(index) = document.files
        .iter()
        .position(|file| file.filename == filename)
    else {
        return Ok(None);
    };
    match change {
        FileChange::SetYanked(yanked) => document.files[index].yanked = yanked.clone(),
        FileChange::Delete => {
            document.files.remove(index);
            document.deleted_files.insert(filename.to_string());
            document.format_version = pnpr_pypi::PROJECT_DOCUMENT_FORMAT_VERSION;
        }
    }
    Ok(Some(document.to_bytes()))
}
