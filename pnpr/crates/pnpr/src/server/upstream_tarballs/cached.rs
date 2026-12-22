use super::{
    super::{
        AppState,
        package_responses::tarball_response,
    },
    UpstreamTarball,
    cached_upstream_tarball,
};
use crate::server::{
    upstream_integrity::cached::hash_cached_file,
    upstream_packuments::lock_upstream_package,
};
use axum::response::Response;
use pnpm_checkable_integrity::CheckableIntegrity;
use pnpr_error::RegistryError;
use pnpr_package_name::CanonicalPackageName;
use pnpr_storage::streaming;
use ssri::Integrity;
use tokio::io::AsyncSeekExt;

pub(super) async fn bound_cached_tarball(
    state: &AppState,
    tarball: &UpstreamTarball<'_>,
) -> Result<Option<Response>, RegistryError> {
    let UpstreamTarball { namespace, name, filename, .. } = *tarball;
    if tarball.manifest_generation.is_none() {
        return Ok(cached_upstream_tarball(state, namespace, name, filename).await);
    }
    let _guard = lock_upstream_package(state, namespace, name).await;
    verified_cached_tarball(state, namespace, name, filename, tarball.integrity).await
}

/// The caller holds the package lock so eviction can only remove the file it checked.
pub(in crate::server) async fn verified_cached_tarball(
    state: &AppState,
    namespace: &str,
    name: &CanonicalPackageName,
    filename: &str,
    integrity: &Integrity,
) -> Result<Option<Response>, RegistryError> {
    let Some((mut file, len)) =
        state.inner.storage.open_upstream_blob(namespace, name, filename).await?
    else {
        return Ok(None);
    };
    let Some(integrity) = CheckableIntegrity::new(integrity) else {
        return Ok(None);
    };
    let (_, checker) = hash_cached_file(&mut file, Some(integrity)).await?;
    if checker.unwrap().result().is_err() {
        drop(file);
        state.inner.storage.remove_upstream_blob(namespace, name, filename).await?;
        return Ok(None);
    }
    file.rewind().await?;
    Ok(Some(tarball_response(streaming::stream_file(file), Some(len))))
}
