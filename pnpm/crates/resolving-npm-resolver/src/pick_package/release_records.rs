//! Release records of versions picked from pnpr's own package document
//! (see `pnpm_registry::parse_install_v2`). An entry of that document may give
//! a version only by what picking reads and what may change after
//! publication; the rest of the version, and every revision other than the
//! selected one, is its release record,
//! `<registry><name>/<version>+r<revision>`. A record never changes, so it is
//! fetched once per install, shared between the picks that need it, and
//! cached on disk with no expiry.

use std::{
    path::PathBuf,
    sync::Arc,
};

use pnpm_network::{
    LocalResponse,
    PackageRequest,
    read_limited_body,
    registry_retry_after,
    retry_async_with_delay,
    should_retry_status,
};
use pnpm_registry::{
    InstallV2Entry,
    PackageVersion,
};
use reqwest::header;
use tokio::sync::OnceCell;

use super::{
    PackageMetaCache,
    PickPackageContext,
    PickPackageError,
    serves_pnpr_format,
};
use crate::{
    RegistryRevisionSelector,
    mirror::{
        RELEASE_RECORDS_DIR,
        RecordKind,
        release_record_path,
        save_meta,
        scoped_meta_dir,
    },
    registry_url::to_registry_url,
};

/// The largest release record read: one version's manifest and the facts
/// about its archives, far below this, so a larger body is refused rather than
/// buffered.
const RELEASE_RECORD_BODY_LIMIT: usize = 8 * 1024 * 1024;

/// The in-flight and fetched records of one install, keyed by URL.
pub(super) type ReleaseRecords = dashmap::DashMap<String, Arc<OnceCell<Arc<PackageVersion>>>>;

/// Whether the current install has verified the caller's read access with
/// the registry for the package whose record is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccessCheck {
    /// The package document was fetched or revalidated from the registry
    /// this install, so the registry answered the access policy.
    RegistryThisInstall,
    /// No registry request for the package this install (a mirror fast
    /// path answered), so a persisted caller-gated record must not be
    /// reused from disk.
    NotThisInstall,
}

/// Where a record may be read from before the registry, and under what
/// access conditions.
pub(crate) struct RecordDiskAccess<'ctx> {
    pub cache_dir: Option<&'ctx std::path::Path>,
    pub forbids_registry: bool,
    /// The access-check contract for reusing a persisted caller-gated
    /// record: reused only on [`AccessCheck::RegistryThisInstall`] (or
    /// offline), so a revoked caller gets the registry's refusal instead
    /// of the saved copy.
    pub access: AccessCheck,
}

/// One release record to read, from disk or from the registry.
pub(crate) struct ReleaseRecordRequest<'ctx> {
    pub disk: RecordDiskAccess<'ctx>,
    pub http: crate::MetadataHttpClient<'ctx>,
    pub registry: &'ctx str,
    pub url: &'ctx str,
    pub name: &'ctx str,
    pub version: &'ctx str,
    pub revision: u64,
}

/// What a record's response allows for on-disk persistence: `immutable`
/// means it never changes at its address, and `private`/`no-store` means
/// the response was scoped to one caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordPersistence {
    /// `immutable`, publicly readable: kept in the shared records dir.
    Shared,
    /// `immutable` and caller-gated: kept in the caller-scoped namespace,
    /// marked as gated.
    Gated,
    /// No `immutable`: the record may still gain archive facts, never kept.
    Ephemeral,
}

impl RecordPersistence {
    /// The on-disk kind a record may be kept as, or `None` when the
    /// response did not mark it `immutable`.
    fn on_disk(self) -> Option<RecordKind> {
        match self {
            Self::Shared => Some(RecordKind::Shared),
            Self::Gated => Some(RecordKind::Gated),
            Self::Ephemeral => None,
        }
    }
}

#[derive(Debug)]
pub(crate) enum ReleaseRecordError {
    NotFound(String),
    Other(String),
}

impl ReleaseRecordError {
    pub(crate) fn into_message(self) -> String {
        match self {
            Self::NotFound(message) | Self::Other(message) => message,
        }
    }
}

impl ReleaseRecordRequest<'_> {
    pub(crate) async fn run(&self) -> Result<Arc<PackageVersion>, ReleaseRecordError> {
        // A publicly served record never varies by caller, so its disk copy
        // is always reusable.
        if let Some(record) = self.cached_record(RecordKind::Shared).await {
            return Ok(record);
        }
        // A caller-gated record is reused from disk only when this install
        // has checked read access with the registry, or when offline leaves
        // no check possible. Otherwise it is fetched again, so the access
        // policy answers on this request.
        let access_checked = match self.disk.access {
            AccessCheck::RegistryThisInstall => true,
            AccessCheck::NotThisInstall => false,
        };
        if (self.disk.forbids_registry || access_checked)
            && let Some(record) = self.cached_record(RecordKind::Gated).await
        {
            return Ok(record);
        }
        if self.disk.forbids_registry {
            return Err(ReleaseRecordError::Other(
                "it is not in the metadata cache, and the registry may not be reached".into(),
            ));
        }
        let (body, persistence) = self.download().await?;
        let record = self.parse(&body).map_err(ReleaseRecordError::Other)?;
        if let Some(kind) = persistence.on_disk()
            && let Some(path) = self.disk_path(kind)
        {
            // A record that fails to persist is fetched again next time.
            let _ = save_meta(&path, &body);
        }
        Ok(record)
    }

    /// The record cached on disk for `kind`, when it parses.
    async fn cached_record(&self, kind: RecordKind) -> Option<Arc<PackageVersion>> {
        let path = self.disk_path(kind)?;
        let body = tokio::fs::read(path).await.ok()?;
        self.parse(&body).ok()
    }

    /// Where the record of `kind` is cached, in the same metadata scope as
    /// its package document, so a caller-gated record stays with its
    /// caller.
    fn disk_path(&self, kind: RecordKind) -> Option<PathBuf> {
        let cache_dir = self.disk.cache_dir?;
        let auth_headers = self.http.auth_headers;
        let scope = auth_headers.metadata_scope(self.url, Some(self.name));
        let meta_dir = scoped_meta_dir(&scope, RELEASE_RECORDS_DIR);
        let address = (self.version, self.revision);
        release_record_path(cache_dir, &meta_dir, self.registry, self.name, address, kind).ok()
    }

    async fn retry_local_response(
        &self,
        first: LocalResponse,
    ) -> Result<reqwest::Response, reqwest::Error> {
        let http = self.http;
        let mut first = Some(first);
        retry_async_with_delay(
            self.url,
            http.retry_opts,
            |(error, delay): &(reqwest::Error, std::time::Duration)| {
                error
                    .status()
                    .is_some_and(should_retry_status)
                    .then_some(*delay)
            },
            || {
                let response = first
                    .take()
                    .or_else(|| {
                        http.auth_headers.fetch_local(
                            self.url,
                            Some(self.name),
                            header::HeaderMap::new(),
                        )
                    })
                    .expect("local route remains available during a resolve");
                async move {
                    let response = response.await;
                    let delay = registry_retry_after(&response);
                    response
                        .error_for_status()
                        .map_err(|error| (error, delay))
                }
            },
        )
        .await
        .map_err(|(error, _)| error)
    }

    /// The record's body and its response's persistence contract: pnpr
    /// marks a record `immutable` once it has derived every fact about the
    /// archive, and `private, no-store` when the package is caller-gated.
    /// Whether a kept gated copy may be reused is [`RecordDiskAccess::access`]'s
    /// contract, decided in [`Self::run`].
    async fn download(&self) -> Result<(Vec<u8>, RecordPersistence), ReleaseRecordError> {
        let local =
            self.http.auth_headers.fetch_local(self.url, Some(self.name), header::HeaderMap::new());
        if let Some(response) = local {
            let response = self.download_local(response).await?;
            return read_release_record_response(response).await;
        }
        let (_guard, response) = self.download_remote().await?;
        read_release_record_response(response).await
    }

    async fn download_local(
        &self,
        response: LocalResponse,
    ) -> Result<reqwest::Response, ReleaseRecordError> {
        self.retry_local_response(response).await
            .map_err(|error| {
                if error.status() == Some(reqwest::StatusCode::NOT_FOUND) {
                    ReleaseRecordError::NotFound(error.to_string())
                } else {
                    ReleaseRecordError::Other(error.to_string())
                }
            })
    }

    async fn download_remote(
        &self,
    ) -> Result<(pnpm_network::ThrottledClientGuard<'_>, reqwest::Response), ReleaseRecordError>
    {
        let http = self.http;
        let name = self.name;
        PackageRequest {
            url: self.url,
            package: name,
            auth: http.auth_headers,
            headers: header::HeaderMap::from_iter([(
                header::ACCEPT,
                header::HeaderValue::from_static("application/json"),
            )]),
            method: reqwest::Method::GET,
            priority: pnpm_network::UNPRIORITIZED,
        }
        .send(http.http_client, http.retry_opts)
        .await
        .map_err(|error| error.to_string())
        .map_err(ReleaseRecordError::Other)
    }

    /// The record in `body`, checked to name the picked version.
    fn parse(&self, body: &[u8]) -> Result<Arc<PackageVersion>, String> {
        let record = pnpm_registry::parse_release_record(body).map_err(|error| error.to_string())?;
        if record.name != self.name || record.version.to_string() != self.version {
            return Err(format!("it describes {}@{}", record.name, record.version));
        }
        Ok(Arc::new(record))
    }
}

async fn read_release_record_response(
    response: reqwest::Response,
) -> Result<(Vec<u8>, RecordPersistence), ReleaseRecordError> {
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        let error = response.error_for_status().expect_err("404 is an error status");
        return Err(ReleaseRecordError::NotFound(error.to_string()));
    }
    let response = response
        .error_for_status()
        .map_err(|error| error.to_string())
        .map_err(ReleaseRecordError::Other)?;
    let persistence = record_persistence(response.headers());
    let body = read_limited_body(response, RELEASE_RECORD_BODY_LIMIT).await
        .map_err(|error| error.to_string())
        .map_err(ReleaseRecordError::Other)?;
    if body.truncated {
        return Err(ReleaseRecordError::Other(format!(
            "it is larger than {RELEASE_RECORD_BODY_LIMIT} bytes",
        )));
    }
    Ok((body.bytes, persistence))
}

/// A record's persistence from every `Cache-Control` line, with directive
/// names compared case-insensitively: `immutable` when the record never
/// changes at its address, combined with `private`/`no-store` when the
/// response was scoped to one caller.
fn record_persistence(headers: &header::HeaderMap) -> RecordPersistence {
    let mut immutable = false;
    let mut gated = false;
    let directives = headers
        .get_all(header::CACHE_CONTROL)
        .iter()
        .map(header::HeaderValue::to_str)
        .filter_map(Result::ok)
        .flat_map(|value| value.split(','))
        .map(str::trim);
    for directive in directives {
        immutable |= directive.eq_ignore_ascii_case("immutable");
        gated |=
            directive.eq_ignore_ascii_case("no-store") || directive.eq_ignore_ascii_case("private");
    }
    match (immutable, gated) {
        (true, true) => RecordPersistence::Gated,
        (true, false) => RecordPersistence::Shared,
        (false, _) => RecordPersistence::Ephemeral,
    }
}

/// The picked `version`, read from the release record it needs: the
/// requested revision's when a `+r<N>` override names a revision other than
/// the selected one, else the selected revision's when the document left the
/// version's manifest out. What may change after publication (the
/// deprecation and the trust evidence) always comes from the document.
pub(super) async fn with_release_record<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    registry: &str,
    version: Arc<PackageVersion>,
    requested: Option<&RegistryRevisionSelector>,
    access: impl FnOnce() -> AccessCheck,
) -> Result<Arc<PackageVersion>, PickPackageError> {
    if !serves_pnpr_format(ctx, registry) {
        return Ok(version);
    }
    let Some(revision) = record_revision(&version, registry, requested)? else {
        return Ok(version);
    };
    let record = release_record(ctx, registry, &version, revision, access()).await?;
    let mut picked = PackageVersion::clone(&record);
    picked.deprecated.clone_from(&version.deprecated);
    picked.npm_user.clone_from(&version.npm_user);
    picked.dist.attestations.clone_from(&version.dist.attestations);
    // The record's address names its revision, whatever the record says: a
    // revision-aware version installs that revision's tar, any other version
    // its canonical tarball.
    picked.dist.revision =
        version.dist.revision.is_some().then(|| serde_json::Value::from(revision));
    Ok(Arc::new(picked))
}

/// The revision whose release record the pick needs, if any. A version
/// outside the revision protocol has only its original, revision 0, so an
/// override naming another one is left for the revision check to reject.
fn record_revision(
    version: &PackageVersion,
    registry: &str,
    requested: Option<&RegistryRevisionSelector>,
) -> Result<Option<u64>, crate::InvalidTarballRevisionMetadataError> {
    let Some(entry) = version.dist.install_v2_entry() else {
        return Ok(None);
    };
    let selected = parse_selected_revision(version, registry)?;
    if let Some(RegistryRevisionSelector::Valid(requested)) = requested {
        match selected {
            Some(selected) if selected != *requested => return Ok(Some(*requested)),
            None if *requested != 0 => return Ok(None),
            _ => {}
        }
    }
    Ok((entry == InstallV2Entry::External).then(|| selected.unwrap_or(0)))
}

fn parse_selected_revision(
    version: &PackageVersion,
    registry: &str,
) -> Result<Option<u64>, crate::InvalidTarballRevisionMetadataError> {
    version.dist.revision
        .as_ref()
        .map(|raw| {
            raw.as_u64()
                .ok_or_else(|| "the revision is not a nonnegative safe integer".to_string())
                .and_then(|num| {
                    pnpm_lockfile::TarballRevision::try_from(num)
                        .map(pnpm_lockfile::TarballRevision::get)
                        .map_err(|error| error.to_string())
                })
        })
        .transpose()
        .map_err(|reason| {
            let tarball = if version.dist.tarball.is_empty() {
                pnpm_lockfile::npm_tarball_url(
                    &version.name,
                    &version.version.to_string(),
                    pnpm_lockfile::TarballUrlOptions {
                        registry,
                        server_type: Some(pnpm_lockfile::RegistryServerType::Pnpr),
                    },
                )
            } else {
                version.dist.tarball.clone()
            };
            crate::InvalidTarballRevisionMetadataError::new(&tarball, reason)
        })
}

async fn release_record<Cache: PackageMetaCache>(
    ctx: &PickPackageContext<'_, Cache>,
    registry: &str,
    version: &PackageVersion,
    revision: u64,
    access: AccessCheck,
) -> Result<Arc<PackageVersion>, PickPackageError> {
    let version_str = version.version.to_string();
    let url = format!("{}/{version_str}+r{revision}", to_registry_url(registry, &version.name));
    let cell = Arc::clone(
        ctx.metadata.fetch_locker.release_records
            .entry(url.clone())
            .or_default()
            .value(),
    );
    let fetch = ReleaseRecordRequest {
        disk: RecordDiskAccess {
            cache_dir: ctx.metadata.cache_dir,
            forbids_registry: ctx.cache_policy.network.forbids_registry(),
            access,
        },
        http: ctx.metadata.http,
        registry,
        url: &url,
        name: &version.name,
        version: &version_str,
        revision,
    };
    cell.get_or_try_init(|| async { fetch.run().await.map_err(ReleaseRecordError::into_message) })
        .await
        .cloned()
        .map_err(|error| PickPackageError::ReleaseRecord { url: url.clone(), error })
}

#[cfg(test)]
mod tests;
