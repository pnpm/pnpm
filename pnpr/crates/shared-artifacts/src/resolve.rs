use super::{
    OwnerAccess,
    SharedArtifactStore,
    artifact_identity::{
        artifact_matches_candidate,
        entry_digest,
        is_variant_file,
        object_name,
        owner_key,
    },
    bad_request,
    protocol_error,
};
use futures_util::{
    StreamExt as _,
    TryFutureExt as _,
    TryStreamExt as _,
    future::try_join_all,
    stream,
};
use object_store::{
    ObjectMeta,
    path::Path as ObjectPath,
};
use pnpm_shared_artifact_protocol::{
    ArtifactCandidate,
    ArtifactVariant,
    MAX_CANDIDATES,
    MAX_RESOLVE_RESPONSE_SIZE,
    MAX_VARIANTS_PER_CANDIDATE,
    ResolveArtifactsRequest,
    ResolveArtifactsResponse,
    ResolvedArtifact,
    SignedArtifactEnvelope,
};
use pnpr_error::{
    RegistryError,
    Result,
};
use std::{
    collections::HashSet,
    future::ready,
    sync::atomic::{
        AtomicUsize,
        Ordering as AtomicOrdering,
    },
};
use tokio::sync::Semaphore;

/// Candidates one lookup resolves at once, and variant reads it has in
/// flight across them. Each candidate costs an object-store listing and then
/// a read of each of its variants.
pub(super) const RESOLVE_CONCURRENCY: usize = 16;

/// What the candidates of one lookup share while they resolve at once.
struct LookupLimits {
    budget: ResolveBudget,
    variant_reads: Semaphore,
}

impl SharedArtifactStore {
    pub async fn resolve(
        &self,
        caller: &(impl OwnerAccess + ?Sized),
        body: &[u8],
    ) -> Result<ResolveArtifactsResponse> {
        let request = parse_lookup(body)?;
        let limits = LookupLimits {
            budget: ResolveBudget::starting_at(serialized_size(&ResolveArtifactsResponse {
                artifacts: Vec::new(),
            })?),
            variant_reads: Semaphore::new(RESOLVE_CONCURRENCY),
        };
        // Built before the stream rather than in a `map` closure: a closure
        // returning a borrowing future fails the router's `Send` check.
        let resolutions: Vec<_> = request.candidates
            .iter()
            .enumerate()
            .map(|(index, candidate)| {
                self.resolve_candidate(caller, candidate, &limits)
                    .map_ok(move |resolution| (index, resolution))
            })
            .collect();
        let mut resolutions = stream::iter(resolutions).buffer_unordered(RESOLVE_CONCURRENCY);
        // Charged as each candidate lands, so a lookup over budget stops
        // before resolving the candidates still queued.
        let mut resolved = Vec::new();
        while let Some((index, resolution)) = resolutions.try_next().await? {
            let Some(artifact) = resolution else { continue };
            limits.budget.add_response(&artifact, !resolved.is_empty())?;
            resolved.push((index, artifact));
        }
        resolved.sort_unstable_by_key(|(index, _)| *index);
        Ok(ResolveArtifactsResponse {
            artifacts: resolved
                .into_iter()
                .map(|(_, artifact)| artifact)
                .collect(),
        })
    }

    async fn resolve_candidate(
        &self,
        caller: &(impl OwnerAccess + ?Sized),
        candidate: &ArtifactCandidate,
        limits: &LookupLimits,
    ) -> Result<Option<ResolvedArtifact>> {
        let owner = match owner_key(caller, &candidate.owner) {
            Ok(owner) => owner,
            Err(RegistryError::Forbidden { .. }) => return Ok(None),
            Err(err) => return Err(err),
        };
        let entry = entry_digest(&candidate.key, &candidate.subject);
        let prefix = format!("{owner}/entries/{entry}/");
        let prefix = self.object_path(&prefix);
        let entries: Vec<ObjectMeta> = self.store
            .list(Some(&prefix))
            .map_err(RegistryError::from)
            .try_filter(|entry| ready(is_variant_file(object_name(&entry.location))))
            .take(MAX_VARIANTS_PER_CANDIDATE)
            .and_then(|entry| ready(limits.budget.add_scan(entry.size).map(|()| entry)))
            .try_collect()
            .await?;
        let variants: Vec<ArtifactVariant> = try_join_all(
            entries
                .iter()
                .map(|entry| {
                    self.read_matching_variant(&entry.location, candidate, &limits.variant_reads)
                }),
        )
        .await?
        .into_iter()
        .flatten()
        .collect();
        Ok((!variants.is_empty()).then(|| ResolvedArtifact {
            key: candidate.key.clone(),
            variants,
        }))
    }

    /// The variant stored at `location` when it is a readable artifact built
    /// for `candidate`.
    async fn read_matching_variant(
        &self,
        location: &ObjectPath,
        candidate: &ArtifactCandidate,
        variant_reads: &Semaphore,
    ) -> Result<Option<ArtifactVariant>> {
        let _permit = variant_reads
            .acquire()
            .await
            .map_err(|_| RegistryError::Internal {
                reason: "shared artifact lookup closed its read limit".to_string(),
            })?;
        let Some(bytes) = self.read_object_path(location).await? else {
            return Ok(None);
        };
        let Ok(envelope) = serde_json::from_slice::<SignedArtifactEnvelope>(&bytes) else {
            return Ok(None);
        };
        let Ok((payload, _)) = envelope.decode_payload() else {
            return Ok(None);
        };
        Ok(artifact_matches_candidate(&payload, candidate).then_some(ArtifactVariant { envelope }))
    }
}

fn parse_lookup(body: &[u8]) -> Result<ResolveArtifactsRequest> {
    let request: ResolveArtifactsRequest = serde_json::from_slice(body)
        .map_err(|err| bad_request(format!("invalid shared artifact lookup: {err}")))?;
    if request.candidates.len() > MAX_CANDIDATES {
        return Err(bad_request(format!(
            "lookup contains {} candidates; limit is {MAX_CANDIDATES}",
            request.candidates.len(),
        )));
    }
    let mut seen = HashSet::with_capacity(request.candidates.len());
    for candidate in &request.candidates {
        candidate.validate().map_err(|err| protocol_error(&err))?;
        if !seen.insert(candidate.key.as_str()) {
            return Err(bad_request("lookup contains a duplicate candidate".to_string()));
        }
    }
    Ok(request)
}

/// The bytes one lookup may scan and answer with, shared by the candidates
/// it resolves concurrently.
pub(super) struct ResolveBudget {
    used_bytes: AtomicUsize,
}

impl ResolveBudget {
    pub(super) fn starting_at(used_bytes: usize) -> Self {
        Self { used_bytes: AtomicUsize::new(used_bytes) }
    }

    pub(super) fn add_scan(&self, bytes: u64) -> Result<()> {
        self.add(usize::try_from(bytes).unwrap_or(usize::MAX))
    }

    pub(super) fn add_response(
        &self,
        artifact: &ResolvedArtifact,
        needs_comma: bool,
    ) -> Result<()> {
        self.add(serialized_size(artifact)? + usize::from(needs_comma))
    }

    fn add(&self, bytes: usize) -> Result<()> {
        self.used_bytes
            .try_update(AtomicOrdering::Relaxed, AtomicOrdering::Relaxed, |used| {
                used.checked_add(bytes)
                    .filter(|total| *total <= MAX_RESOLVE_RESPONSE_SIZE)
            })
            .map(drop)
            .map_err(|_| resolve_limit_error())
    }
}

/// The length of `value`'s JSON, counted without buffering it.
fn serialized_size(value: &impl serde::Serialize) -> Result<usize> {
    let mut counter = ByteCounter(0);
    serde_json::to_writer(&mut counter, value)?;
    Ok(counter.0)
}

struct ByteCounter(usize);

impl std::io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn resolve_limit_error() -> RegistryError {
    bad_request(format!(
        "shared artifact lookup exceeds the {MAX_RESOLVE_RESPONSE_SIZE}-byte budget",
    ))
}
