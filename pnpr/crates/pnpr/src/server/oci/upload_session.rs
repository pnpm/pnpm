use super::{
    super::{
        authentication::Action,
        package_reads::{
            RegistrySource,
            hosted_read_namespace,
        },
    },
    ECOSYSTEM,
    OciTarget,
    Refusal,
    Request,
    error,
    query_param,
    response::{
        accepted,
        created,
        method_not_allowed,
        no_content,
        range_not_satisfiable,
        registry_error,
    },
    upload_body::{
        append_body,
        hash_upload,
        parse_content_range,
        upload_lock_key,
    },
};
use crate::server::authentication::{
    AuthorizationDecision,
    authorize_without_owners,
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
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::{
    Storage,
    upload::BlobUpload,
};

impl Request {
    pub(super) async fn mount_blob(
        &self,
        destination: &Storage,
        target: &OciTarget,
        mount: &str,
        from: &str,
    ) -> Result<Option<Response>, RegistryError> {
        let Ok(digest) = Digest::parse(mount) else { return Ok(None) };
        let Ok((source_key, source)) = self.hosted_source(from) else { return Ok(None) };
        if self.token_forbids_pull(source_key.as_str())? {
            return Ok(None);
        }
        let source_namespace = match hosted_read_namespace(
            &self.state,
            &self.identity,
            &source,
            source_key.as_str(),
        ) {
            Ok(namespace) => namespace,
            Err(
                RegistryError::Unauthenticated { .. }
                | RegistryError::Forbidden { .. }
                | RegistryError::NotFound,
            ) => return Ok(None),
            Err(err) => return Err(err),
        };
        let source_storage = self.state.inner.storage.for_hosted(&source_namespace, ECOSYSTEM);
        let Some((body, _)) =
            source_storage.open_hosted_blob(&source_key, &digest.blob_filename()).await?
        else {
            return Ok(None);
        };
        let upload = destination.begin_blob_upload(&target.key, target.publisher.user_id()).await?;
        if let Err(refusal) =
            append_body(destination, &upload, body, self.state.inner.config.http.oci.max_blob_bytes)
                .await
        {
            destination.abort_blob_upload(&upload).await?;
            return Ok(Some(refusal.respond()));
        }
        Ok(Some(self.finish_upload(destination, upload, target, mount).await))
    }

    /// `POST /v2/<name>/blobs/uploads/`: start an upload, or complete one in
    /// a single request when the client sends `?digest=`.
    pub(super) async fn start_upload(&self, name: &str, body: Body) -> Response {
        if self.method != Method::POST {
            return method_not_allowed();
        }
        let target = match self.publish_target(name).await {
            Ok(target) => target,
            Err(refusal) => return refusal.respond(),
        };
        let storage = self.state.inner.storage.for_hosted(&target.namespace, ECOSYSTEM);
        if let (Some(mount), Some(from)) =
            (query_param(Some(&self.query), "mount"), query_param(Some(&self.query), "from"))
        {
            match self.mount_blob(&storage, &target, &mount, &from).await {
                Ok(Some(response)) => return response,
                Ok(None) => {}
                Err(err) => return registry_error(err),
            }
        }
        let upload = match storage.begin_blob_upload(&target.key, target.publisher.user_id()).await
        {
            Ok(upload) => upload,
            Err(err) => return registry_error(err),
        };
        if let Err(refusal) =
            append_body(&storage, &upload, body, self.state.inner.config.http.oci.max_blob_bytes)
                .await
        {
            let _ = storage.abort_blob_upload(&upload).await;
            return refusal.respond();
        }
        match self.digest.as_deref() {
            Some(digest) => self.finish_upload(&storage, upload, &target, digest).await,
            None => self.upload_progress(&target.key, &upload).await,
        }
    }

    /// `PATCH`/`PUT`/`GET`/`DELETE /v2/<name>/blobs/uploads/<id>`.
    pub(super) async fn upload(&self, name: &str, id: &str, body: Body) -> Response {
        let target = match self.publish_target(name).await {
            Ok(target) => target,
            Err(refusal) => return refusal.respond(),
        };
        // One upload is one sequence of bytes, so its requests are serialized:
        // two chunks appending at once, or a chunk landing between the hash
        // and the promotion, would store bytes that are not the digest they
        // are stored under.
        let _guard = self.state.inner.locks.packages.lock(&upload_lock_key(id)).await;
        let storage = self.state.inner.storage.for_hosted(&target.namespace, ECOSYSTEM);
        let upload =
            match storage.open_blob_upload(&target.key, target.publisher.user_id(), id).await {
                Ok(Some(upload)) => upload,
                Ok(None) => return error(ErrorCode::BlobUploadUnknown, "no such upload"),
                Err(err) => return registry_error(err),
            };
        match self.method {
            Method::PATCH => self.append_chunk(&storage, &target.key, &upload, body).await,
            Method::PUT => self.complete_upload(&storage, &target, upload, body).await,
            Method::GET => self.upload_progress(&target.key, &upload).await,
            Method::DELETE => match storage.abort_blob_upload(&upload).await {
                Ok(_) => no_content(StatusCode::NO_CONTENT),
                Err(err) => registry_error(err),
            },
            _ => method_not_allowed(),
        }
    }

    /// Append one chunk of an upload and report the session's new offset.
    pub(super) async fn append_chunk(
        &self,
        storage: &pnpr_storage::Storage,
        key: &CanonicalPackageName,
        upload: &BlobUpload,
        body: Body,
    ) -> Response {
        if let Err(response) = self.check_chunk_start(key, upload).await {
            return response;
        }
        let appended =
            append_body(storage, upload, body, self.state.inner.config.http.oci.max_blob_bytes)
                .await;
        match appended {
            Ok(()) => self.upload_progress(key, upload).await,
            Err(refusal) => refusal.respond(),
        }
    }

    /// Append the last bytes of an upload and promote it to the blob its
    /// digest names.
    pub(super) async fn complete_upload(
        &self,
        storage: &pnpr_storage::Storage,
        target: &OciTarget,
        upload: BlobUpload,
        body: Body,
    ) -> Response {
        let Some(digest) = self.digest.as_deref() else {
            return error(ErrorCode::DigestInvalid, "a completed upload must name its digest");
        };
        let appended =
            append_body(storage, &upload, body, self.state.inner.config.http.oci.max_blob_bytes)
                .await;
        if let Err(refusal) = appended {
            return refusal.respond();
        }
        self.finish_upload(storage, upload, target, digest).await
    }

    /// Refuse a chunk that does not continue where the upload left off, so a
    /// retry cannot silently interleave bytes.
    pub(super) async fn check_chunk_start(
        &self,
        key: &CanonicalPackageName,
        upload: &BlobUpload,
    ) -> Result<(), Response> {
        let Some(range) = self.headers.get(header::CONTENT_RANGE) else { return Ok(()) };
        let Some((start, end)) = range
            .to_str()
            .ok()
            .and_then(parse_content_range)
        else {
            return Err(error(ErrorCode::BlobUploadInvalid, "malformed Content-Range"));
        };
        // A body of a different length than the range declares would leave
        // the upload somewhere neither side named. Checked against the
        // declared length before anything is written, rather than against
        // where the upload ended up afterwards.
        //
        // The span is computed with a ceiling rather than plain arithmetic:
        // `0-18446744073709551615` is a range a client can send, and one more
        // than it does not fit the number that holds it.
        let Some(span) = end
            .checked_sub(start)
            .and_then(|span| span.checked_add(1))
        else {
            return Err(error(ErrorCode::BlobUploadInvalid, "Content-Range is not a real span"));
        };
        let limit = self.state.inner.config.http.oci.max_blob_bytes;
        if span > limit {
            return Err(error(
                ErrorCode::SizeInvalid,
                format!("a blob may not exceed {limit} bytes"),
            ));
        }
        if let Some(declared) = self.content_length()
            && declared != span
        {
            return Err(error(
                ErrorCode::BlobUploadInvalid,
                "Content-Length disagrees with Content-Range",
            ));
        }
        let offset = upload.offset().await.map_err(registry_error)?;
        if start == offset {
            return Ok(());
        }
        // The refusal carries where the upload actually stands, so the client
        // can resume rather than start over.
        Err(range_not_satisfiable(&self.base, key.as_str(), upload.id(), offset))
    }

    pub(super) fn content_length(&self) -> Option<u64> {
        self.headers
            .get(header::CONTENT_LENGTH)?
            .to_str()
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    pub(super) async fn upload_progress(
        &self,
        key: &CanonicalPackageName,
        upload: &BlobUpload,
    ) -> Response {
        match upload.offset().await {
            Ok(offset) => {
                let mut response = accepted(&self.base, key.as_str(), upload.id(), offset);
                if let Some(limit) = self.state.inner.config.http.oci.chunk_max_bytes {
                    response
                        .headers_mut()
                        .insert("oci-chunk-max-length", axum::http::HeaderValue::from(limit.get()));
                }
                response
            }
            Err(err) => registry_error(err),
        }
    }

    /// Verify a finished upload against the digest the client promised and
    /// promote it into the repository.
    pub(super) async fn finish_upload(
        &self,
        storage: &Storage,
        upload: BlobUpload,
        target: &OciTarget,
        digest: &str,
    ) -> Response {
        let digest = match verify_upload_digest(storage, &upload, digest).await {
            Ok(digest) => digest,
            Err(response) => return response,
        };
        let required_owner = match self.required_owner_for_completion(target) {
            Ok(owner) => owner,
            Err(refusal) => {
                let _ = storage.abort_blob_upload(&upload).await;
                return refusal.respond();
            }
        };
        let filename = digest.blob_filename();
        let id =
            pnpr_storage::BlobId::parse(&filename).expect("a digest's file name is an identity");
        match storage.finalize_uploaded_blob_for_owner(
            upload,
            &target.key,
            (&filename, id),
            required_owner,
        )
        .await
        {
            Ok(()) => {
                created(&format!("{}/{}/blobs/{digest}", self.base, target.key.as_str()), &digest)
            }
            Err(RegistryError::Forbidden { action, resource, .. }) => {
                registry_error(RegistryError::Forbidden {
                    user: target.publisher
                        .username()
                        .unwrap_or_default()
                        .to_string(),
                    action,
                    resource,
                })
            }
            Err(err) => registry_error(err),
        }
    }

    fn required_owner_for_completion<'target>(
        &self,
        target: &'target OciTarget,
    ) -> Result<Option<&'target str>, Refusal> {
        let source = RegistrySource::Hosted(target.registry.clone());
        match authorize_without_owners(
            &self.state,
            &target.publisher,
            &source,
            target.key.as_str(),
            Action::Publish,
        )? {
            AuthorizationDecision::AllowedWithoutOwners => Ok(None),
            AuthorizationDecision::NeedsOwners => Ok(target.publisher.user_id()),
        }
    }
}

async fn verify_upload_digest(
    storage: &Storage,
    upload: &BlobUpload,
    digest: &str,
) -> Result<Digest, Response> {
    let Ok(digest) = Digest::parse(digest) else {
        let _ = storage.abort_blob_upload(upload).await;
        return Err(error(ErrorCode::DigestInvalid, "not a supported digest"));
    };
    match hash_upload(upload).await {
        Ok(actual) if actual == digest => Ok(digest),
        Ok(_) => {
            let _ = storage.abort_blob_upload(upload).await;
            Err(error(ErrorCode::DigestInvalid, "uploaded bytes do not match the digest"))
        }
        Err(err) => Err(registry_error(err)),
    }
}
