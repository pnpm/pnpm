use super::{
    super::{
        AppState,
        package_responses::TarballDist,
        timed,
    },
    UpstreamTarball,
    parse_tarball_dist,
};
use pnpr_error::RegistryError;
use pnpr_upstream::{
    FetchOutcome,
    Upstream,
    UpstreamTarballRoute,
};

pub(super) fn should_refresh_signed_tarball_url(
    route: &UpstreamTarballRoute,
    err: &RegistryError,
) -> bool {
    matches!(route, UpstreamTarballRoute::Url(url) if url.contains('?'))
        && matches!(err, RegistryError::UpstreamStatus { status: 401 | 403 | 410, .. })
}

pub(super) async fn retry_expired_signed_tarball(
    state: &AppState,
    upstream: &Upstream,
    tarball: UpstreamTarball<'_>,
    initial_err: RegistryError,
) -> Result<FetchOutcome<pnpm_network::ThrottledResponse>, RegistryError> {
    if !matches!(tarball.route, UpstreamTarballRoute::Url(_)) {
        return Err(initial_err);
    }
    let mut rotated = recent_rotated_tarball_dist(state, upstream, tarball).await?;
    if rotated.is_none()
        && let Some(packument) =
            crate::server::upstream_packuments::reload_upstream_packument_for_expired_tarball(
                state,
                tarball.namespace,
                upstream,
                tarball.name,
            )
            .await?
    {
        rotated = rotated_tarball_dist(state, (upstream, packument), tarball).await?;
    }
    let Some(dist) = rotated else {
        return Err(initial_err);
    };
    crate::server::osv_filtering::ensure_osv_allowed(state, tarball.name, &dist.version)?;
    let bound = (upstream, tarball.namespace, tarball.name);
    crate::server::release_age::ensure_upstream_version_allowed(
        state,
        bound,
        &dist.version,
        &dist.published,
    )
    .await?;
    state.inner.proxy.dists.version_tgzs.invalidate_version(
        tarball.namespace.to_owned(),
        tarball.name,
        dist.version,
    );
    timed(
        "tarball:upstream_fetch",
        tarball.name.as_str(),
        upstream.fetch_declared_tarball_response(tarball.name, tarball.filename, &dist.route),
    )
    .await
}

async fn recent_rotated_tarball_dist(
    state: &AppState,
    upstream: &Upstream,
    tarball: UpstreamTarball<'_>,
) -> Result<Option<TarballDist>, RegistryError> {
    if !upstream.caches() {
        return Ok(None);
    }
    let ttl = crate::server::upstream_packuments::REFETCH_INTERVAL;
    let Some(recent) =
        state.inner.storage.read_upstream_document(tarball.namespace, tarball.name, ttl).await?
    else {
        return Ok(None);
    };
    rotated_tarball_dist(state, (upstream, recent), tarball).await
}

async fn rotated_tarball_dist(
    state: &AppState,
    (upstream, packument): (&Upstream, Vec<u8>),
    tarball: UpstreamTarball<'_>,
) -> Result<Option<TarballDist>, RegistryError> {
    Ok(parse_tarball_dist(state, packument, (upstream, tarball.name), tarball.filename)
        .await?
        .filter(|dist| dist.integrity == *tarball.integrity)
        .filter(|dist| dist.route != *tarball.route))
}
