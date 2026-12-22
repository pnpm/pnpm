use super::{
    super::{
        authentication::{
            Action,
            Ownership,
            authorize_with_ownership,
        },
        documents::lookup_in_hosted_document,
        package_reads::RegistrySource,
    },
    HostedRepo,
    OciPublication,
    Refusal,
    Request,
    error,
    response::{
        ResponseBody,
        created,
        hosted_manifest_response,
        insert_header,
        method_not_allowed,
        no_content,
        registry_error,
        unknown_repository,
    },
    upload_body::{
        collect_body,
        read_manifest_bytes,
    },
};
use axum::{
    body::Body,
    http::{
        Method,
        StatusCode,
        header,
    },
    response::Response,
};
use pnpr_error::RegistryError;
use pnpr_oci::{
    Digest,
    ErrorCode,
    ImageDocument,
    ManifestRemoval,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::{
    DOCUMENT_WRITE_RETRIES,
    DocumentUpdate,
    database::HostedLookup,
};

impl Request {
    /// `HEAD`/`GET`/`PUT`/`DELETE /v2/<name>/manifests/<reference>`.
    pub(super) async fn manifest(&self, name: &str, reference: &str, body: Body) -> Response {
        match self.method {
            Method::GET | Method::HEAD => self.read_manifest(name, reference).await,
            Method::PUT => self.write_manifest(name, reference, body).await,
            Method::DELETE => self.delete_manifest(name, reference).await,
            _ => method_not_allowed(),
        }
    }

    pub(super) async fn read_manifest(&self, name: &str, reference: &str) -> Response {
        if let Some((key, source)) = self.upstream_source(name) {
            return self.proxy_manifest(&key, &source, reference).await;
        }
        let repo = match self.hosted_repo(name) {
            Ok(repo) => repo,
            Err(refusal) => return refusal.respond(),
        };
        let requested = reference.to_string();
        let entry = match lookup_in_hosted_document::<ImageDocument, _>(
            &self.state,
            &self.identity,
            &repo.source,
            &repo.key,
            move |document| document.resolve(&requested).cloned(),
        )
        .await
        {
            Ok(HostedLookup::Found(entry)) => entry,
            Ok(HostedLookup::Absent) => return unknown_repository(name).respond(),
            Ok(HostedLookup::Missing) => {
                return error(ErrorCode::ManifestUnknown, "no such manifest or tag");
            }
            Err(err) => return registry_error(err),
        };
        // A manifest is small enough to answer from memory, and the response
        // carries its digest and media type either way.
        let bytes = match read_manifest_bytes(
            &repo.storage,
            &repo.key,
            &entry.digest.blob_filename(),
            self.state.inner.config.http.oci.max_manifest_bytes,
        )
        .await
        {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return error(ErrorCode::ManifestUnknown, "no such manifest"),
            Err(err) => return registry_error(err),
        };
        let response =
            hosted_manifest_response(bytes, entry, ResponseBody::for_method(&self.method));
        self.caller_scoped(Some(repo.key.as_str()), response)
    }

    pub(super) async fn write_manifest(&self, name: &str, reference: &str, body: Body) -> Response {
        let publication = match self.manifest_publication(name, reference, body).await {
            Ok(publication) => publication,
            Err(refusal) => return refusal.respond(),
        };
        let digest = publication.digest.clone();
        let key = publication.key.clone();
        let subject = publication.subject();
        let _guard = self.state.inner.locks.packages.lock(key.as_str()).await;
        let staged = match publication.stage(&self.state).await {
            Ok(staged) => staged,
            Err(refusal) => return refusal.respond(),
        };
        match super::super::publishing::commit_publishes(&self.state, vec![staged]).await {
            Ok(()) => {
                let mut response =
                    created(&format!("{}/{}/manifests/{digest}", self.base, key.as_str()), &digest);
                if let Some(subject) = subject {
                    insert_header(&mut response, "oci-subject", &subject.to_string());
                }
                response
            }
            Err(err) => registry_error(err),
        }
    }

    pub(super) async fn delete_manifest(&self, name: &str, reference: &str) -> Response {
        let repo = match self.hosted_repo(name) {
            Ok(repo) => repo,
            Err(refusal) => return refusal.respond(),
        };
        let _guard = self.state.inner.locks.packages.lock(repo.key.as_str()).await;
        let mut referenced_child = None;
        let outcome = self.update_manifest_deletion(&repo, reference, &mut referenced_child).await;
        match outcome {
            Ok(DocumentUpdate::Written) => {
                self.log_oci_manifest_deleted(repo.key.as_str(), reference);
                no_content(StatusCode::ACCEPTED)
            }
            Ok(DocumentUpdate::NotFound) => match referenced_child {
                Some(digest) => {
                    error(ErrorCode::Denied, format!("{digest} is referenced by a retained index"))
                }
                None => error(ErrorCode::ManifestUnknown, "no such manifest or tag"),
            },
            Err(err) => registry_error(err),
        }
    }

    async fn update_manifest_deletion(
        &self,
        repo: &HostedRepo,
        reference: &str,
        referenced_child: &mut Option<Digest>,
    ) -> Result<DocumentUpdate, RegistryError> {
        let source = RegistrySource::Hosted(repo.source.clone());
        let mut authorized = false;
        let outcome = repo.storage.update_hosted_document_with_retry(
            &repo.key,
            DOCUMENT_WRITE_RETRIES,
            self.identity.user_id(),
            |existing| {
                *referenced_child = None;
                let Some(bytes) = existing else { return Ok(None) };
                let document = ImageDocument::parse(bytes).map_err(RegistryError::Json)?;
                let ownership = Ownership::Owners(&document.owners);
                authorize_with_ownership(
                    &self.state,
                    &self.identity,
                    &source,
                    (repo.key.as_str(), &ownership),
                    Action::Delete,
                )?;
                authorized = true;
                remove_manifest_or_tag(document, &repo.key, reference, referenced_child)
            },
        )
        .await?;
        if !authorized {
            self.authorize_unpublish(repo).await?;
        }
        Ok(outcome)
    }

    fn log_oci_manifest_deleted(&self, repository: &str, reference: &str) {
        let actor = crate::audit::Actor::of(&self.identity);
        crate::audit!(
            actor,
            "oci.delete_manifest",
            repository = %repository,
            reference = %reference,
            "oci manifest deleted",
        );
    }

    pub(super) async fn manifest_publication(
        &self,
        name: &str,
        reference: &str,
        body: Body,
    ) -> Result<OciPublication, Refusal> {
        let target = self.publish_target(name).await?;
        let content_type = self.headers
            .get(header::CONTENT_TYPE)
            .map(reqwest::header::HeaderValue::to_str)
            .and_then(Result::ok);
        let bytes = collect_body(body, self.state.inner.config.http.oci.max_manifest_bytes).await?;
        OciPublication::new(
            target,
            reference.to_string(),
            bytes,
            content_type,
            self.state.inner.config.http.oci.max_manifest_bytes,
        )
    }
}

fn remove_manifest_or_tag(
    mut document: ImageDocument,
    key: &CanonicalPackageName,
    reference: &str,
    referenced_child: &mut Option<Digest>,
) -> Result<Option<Vec<u8>>, RegistryError> {
    if document.format_version > pnpr_oci::IMAGE_DOCUMENT_FORMAT_VERSION {
        return Err(RegistryError::DocumentFormatTooNew {
            document: key.as_str().to_string(),
            format_version: document.format_version,
            supported_version: pnpr_oci::IMAGE_DOCUMENT_FORMAT_VERSION,
        });
    }
    match Digest::parse(reference) {
        Ok(digest) => match document.remove_manifest(&digest) {
            ManifestRemoval::Removed => {}
            ManifestRemoval::NotFound => return Ok(None),
            ManifestRemoval::ReferencedByIndex => {
                *referenced_child = Some(digest);
                return Ok(None);
            }
        },
        Err(_) => {
            if !document.remove_tag(reference) {
                return Ok(None);
            }
        }
    }
    if document.manifests().is_empty() {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(document.to_bytes()))
}
