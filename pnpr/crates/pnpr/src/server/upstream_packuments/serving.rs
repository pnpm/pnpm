use super::{
    super::{
        AppState,
        not_found,
        package_responses::{
            packument_response,
            processing::admission::DocumentSource,
        },
        request_access::{
            authorized_upstream,
            upstream_cache_namespace,
        },
        tar_registry::DistView,
    },
    PackumentRead,
    fetch_coalesced_upstream_packument,
    read_cached_upstream_packument,
};
use axum::{
    body::Bytes,
    http::HeaderMap,
    response::{
        IntoResponse,
        Response,
    },
};
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use pnpr_upstream::Upstream;

pub(in crate::server) async fn serve_packument_via_upstream(
    state: &AppState,
    identity: &Identity,
    headers: &HeaderMap,
    upstream: &str,
    name: &CanonicalPackageName,
    tarball_base: &str,
    view: DistView<'_>,
) -> Response {
    let client = match authorized_upstream(state, identity, upstream, &[name.as_str()]) {
        Ok(client) => client,
        Err(err) => return err.into_response(),
    };
    let revalidate = headers
        .get_all(axum::http::header::CACHE_CONTROL)
        .iter()
        .any(requests_revalidation);
    let ttl = client.packument_ttl().unwrap_or(state.inner.config.http.packument_ttl);
    let release_age =
        match crate::server::release_age::ReleaseAgeFilter::load(state, upstream, name).await {
            Ok(filter) => filter,
            Err(err) => return err.into_response(),
        };
    let view = DistView { release_age: release_age.as_ref(), ..view };
    let document = UpstreamDocument {
        state,
        upstream: &client,
        namespace: upstream_cache_namespace(state, upstream),
        name,
        read: if revalidate { PackumentRead::Revalidate } else { PackumentRead::Cached(ttl) },
        response: DocumentResponse { headers, tarball_base, view },
    };
    match document.cached().await {
        Ok(Some(response)) => response,
        Ok(None) => document.fetched().await,
        Err(err) => err.into_response(),
    }
}

fn requests_revalidation(value: &axum::http::HeaderValue) -> bool {
    value
        .as_bytes()
        .split(|&byte| byte == b',')
        .map(<[u8]>::trim_ascii)
        .any(|directive| directive.eq_ignore_ascii_case(b"no-cache"))
}

struct UpstreamDocument<'a> {
    state: &'a AppState,
    upstream: &'a Upstream,
    namespace: String,
    name: &'a CanonicalPackageName,
    read: PackumentRead,
    response: DocumentResponse<'a>,
}

struct DocumentResponse<'a> {
    headers: &'a HeaderMap,
    tarball_base: &'a str,
    view: DistView<'a>,
}

impl UpstreamDocument<'_> {
    async fn cached(&self) -> Result<Option<Response>, RegistryError> {
        let Some(ttl) = self.read.ttl() else {
            return Ok(None);
        };
        if !self.upstream.caches() {
            return Ok(None);
        }
        let response = async {
            let Some(bytes) =
                read_cached_upstream_packument(self.state, &self.namespace, self.name, ttl).await?
            else {
                return Ok(None);
            };
            self.render(bytes.into()).await.map(Some)
        };
        self.state.inner.packuments.admissions.serve(DocumentSource::Stored, response).await
    }

    async fn fetched(&self) -> Response {
        let document = match fetch_coalesced_upstream_packument(
            self.state,
            &self.namespace,
            self.upstream,
            self.name,
            self.read,
        )
        .await
        {
            Ok(Some(document)) => document,
            Ok(None) => return not_found(),
            Err(err) => return err.into_response(),
        };
        let rendering = self.render(document.bytes.clone());
        let response =
            self.state.inner.packuments.admissions.serve(DocumentSource::Stored, rendering).await;
        drop(document);
        match response {
            Ok(response) => response,
            Err(err) => err.into_response(),
        }
    }

    async fn render(&self, bytes: Bytes) -> Result<Response, RegistryError> {
        let table = self.state.inner.storage.read_tar_integrities(self.name).await?;
        let view = DistView { tar_integrities: Some(&table), ..self.response.view };
        packument_response(
            self.name,
            bytes.into(),
            self.response.tarball_base,
            view,
            self.state,
            crate::server::package_responses::PackumentRequest::Read(self.response.headers),
            self.upstream
                .response_ttl()
                .unwrap_or(self.state.inner.config.http.packument_ttl)
                .as_secs(),
        )
        .await
    }
}
