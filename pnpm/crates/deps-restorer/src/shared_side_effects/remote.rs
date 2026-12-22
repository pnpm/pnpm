use super::{
    BaseCasPaths,
    dependency_package,
    non_empty,
    persisted::{
        decoded_trusted_keys,
        insert_side_effects_map,
        quarantine_remote_side_effects,
        store_holds,
    },
    planning::CandidateGroup,
    platform::artifact_platform,
};
use crate::{
    RemoteSideEffectsQuarantineBySnapshot,
    SideEffectsCacheKey,
    SideEffectsMapsBySnapshot,
    artifact_store_options,
};
use pnpm_config::Config;
use pnpm_lockfile::ProjectSnapshot;
use pnpm_pnpr_client::{
    ArtifactBlobRequest,
    ArtifactFile,
    ArtifactStore,
    OwnerScope,
    PnprClientError,
    RejectedArtifact,
    ResolveArtifactsOptions,
    blob_id,
};
use pnpm_store_dir::{
    CafsFileInfo,
    RemoteSideEffectsOrigin,
    SideEffectsDiff,
    SideEffectsOverlay,
    StoreIndexWriter,
    side_effects_overlay,
};
use std::{
    collections::{
        BTreeMap,
        HashMap,
        HashSet,
    },
    sync::Arc,
};

pub(super) struct ApplyResolvedRemoteArtifacts<'a> {
    pub config: &'a Config,
    pub setup: &'a RemoteCacheSetup,
    pub groups: &'a BTreeMap<String, CandidateGroup>,
    pub base_cas_paths: &'a BaseCasPaths,
    pub side_effects_maps_by_snapshot: &'a mut SideEffectsMapsBySnapshot,
    pub store_index_writer: &'a Arc<StoreIndexWriter>,
}

/// Quarantine the rejected artifacts and overlay the resolved ones.
pub(super) async fn apply_resolved_remote_artifacts(
    inputs: ApplyResolvedRemoteArtifacts<'_>,
    resolved: Option<(BTreeMap<String, pnpm_pnpr_client::VerifiedArtifact>, Vec<RejectedArtifact>)>,
) {
    let server = inputs.setup.store.channel();
    let Some((resolved, rejected_artifacts)) = resolved else {
        return;
    };
    for rejected in rejected_artifacts {
        quarantine_remote_side_effects(&rejected, inputs.groups, server, inputs.store_index_writer)
            .await;
    }

    for (input_key, artifact) in resolved {
        apply_resolved_artifact(
            &ResolvedArtifactContext {
                config: inputs.config,
                store: &inputs.setup.store,
                server,
                groups: inputs.groups,
                base_cas_paths: inputs.base_cas_paths,
                store_index_writer: inputs.store_index_writer,
            },
            &input_key,
            &artifact,
            inputs.side_effects_maps_by_snapshot,
        )
        .await;
    }
}
/// The remote side-effects configuration this install can use, or
/// `None` when the cache is off, misconfigured, or the host platform is
/// not one the shared-artifact protocol describes.
pub(super) struct RemoteCacheSetup {
    pub(super) store: ArtifactStore,
    pub(super) supported_tags: Vec<String>,
    pub(super) trusted_keys: BTreeMap<String, Vec<u8>>,
    pub(super) owner: OwnerScope,
    pub(super) eligible_packages: HashSet<String>,
    /// The host part of the local cache key a restored artifact is filed
    /// under, by the same [`SideEffectsCacheKey`] as a local build.
    pub(super) engine_name: String,
    pub(super) cache_key: SideEffectsCacheKey,
}
pub(super) fn remote_cache_setup(
    config: &Config,
    importers: &HashMap<String, ProjectSnapshot>,
) -> Option<RemoteCacheSetup> {
    if config.ignore_scripts {
        return None;
    }
    let eligible_packages = &config.remote_side_effects_cache.as_ref()?.packages;
    let settings = config.remote_cache_settings();
    let store = match ArtifactStore::from_options(artifact_store_options(config, &settings)) {
        Ok(store) => store?,
        Err(error) => {
            tracing::warn!(target: "pnpm::install", %error, "remote side-effects cache is unusable");
            return None;
        }
    };
    let cache_key = SideEffectsCacheKey::from_config(config);
    let platform = artifact_platform(importers, &cache_key)?;
    let supported_tags = match platform.supported_tags() {
        Ok(tags) => tags,
        Err(error) => {
            tracing::warn!(target: "pnpm::install", %error, "remote side-effects platform is unsupported");
            return None;
        }
    };
    let trusted_keys = decoded_trusted_keys(&settings)?;
    let organization = non_empty(settings.org.as_deref()?)?;
    Some(RemoteCacheSetup {
        store,
        supported_tags,
        trusted_keys,
        owner: OwnerScope::organization(organization.to_string()),
        eligible_packages: eligible_packages
            .iter()
            .cloned()
            .collect(),
        engine_name: cache_key.engine_name(|| platform.node_major())?,
        cache_key,
    })
}
/// Ask the remote cache which of the planned groups it can supply.
/// `None` when the lookup could not run: a failed handshake or query is
/// a cache miss, never an install failure.
pub(super) async fn resolve_remote_artifacts(
    setup: &RemoteCacheSetup,
    groups: &BTreeMap<String, CandidateGroup>,
    remote_side_effects_quarantine_by_snapshot: &RemoteSideEffectsQuarantineBySnapshot,
) -> Option<(BTreeMap<String, pnpm_pnpr_client::VerifiedArtifact>, Vec<RejectedArtifact>)> {
    tracing::debug!(
        target: "pnpm::install",
        candidates = groups.len(),
        "querying remote side-effects cache",
    );
    if let Err(error) = setup.store.handshake().await {
        tracing::warn!(target: "pnpm::install", %error, "remote side-effects cache handshake failed");
        return None;
    }
    let quarantined_envelope_digests = quarantined_digests(
        groups,
        remote_side_effects_quarantine_by_snapshot,
        setup.store.channel(),
    );
    let (rejected_artifacts, on_rejected_artifact) = rejected_artifact_collector();
    let resolved = match setup.store.resolve_artifacts(ResolveArtifactsOptions {
        candidates: groups
            .values()
            .map(|group| group.candidate.clone())
            .collect(),
        supported_tags: setup.supported_tags.clone(),
        trusted_keys: setup.trusted_keys.clone(),
        quarantined_envelope_digests,
        on_rejected_artifact: Some(on_rejected_artifact),
        authorization: None,
        build_policy: artifact_build_policy(setup, groups),
    })
    .await
    {
        Ok(resolved) => resolved,
        Err(error) => {
            tracing::warn!(target: "pnpm::install", %error, "remote side-effects cache lookup failed");
            return None;
        }
    };
    let rejected_artifacts = std::mem::take(&mut *rejected_artifacts.lock().unwrap());
    Some((resolved, rejected_artifacts))
}
type RejectedArtifacts = Arc<std::sync::Mutex<Vec<RejectedArtifact>>>;

/// A list, and the callback that collects the artifacts a lookup rejects
/// into it.
fn rejected_artifact_collector() -> (RejectedArtifacts, Arc<dyn Fn(RejectedArtifact) + Send + Sync>)
{
    let rejected_artifacts = RejectedArtifacts::default();
    let collected = Arc::clone(&rejected_artifacts);
    let on_rejected_artifact = Arc::new(move |rejected| {
        collected.lock().unwrap().push(rejected);
    });
    (rejected_artifacts, on_rejected_artifact)
}
fn artifact_build_policy(
    setup: &RemoteCacheSetup,
    groups: &BTreeMap<String, CandidateGroup>,
) -> pnpm_pnpr_client::ArtifactBuildPolicy {
    pnpm_pnpr_client::ArtifactBuildPolicy {
        eligible_packages: setup.eligible_packages.clone(),
        allowed_builds: groups
            .values()
            .map(|group| dependency_package(&group.candidate).name.clone())
            .collect(),
        ignore_scripts: false,
    }
}
pub(super) fn quarantined_digests(
    groups: &BTreeMap<String, CandidateGroup>,
    remote_side_effects_quarantine_by_snapshot: &RemoteSideEffectsQuarantineBySnapshot,
    server: &str,
) -> BTreeMap<String, HashSet<String>> {
    groups
        .iter()
        .map(|(input_key, group)| {
            let digests = group.snapshots
                .iter()
                .filter_map(|(snapshot_key, _, _)| {
                    remote_side_effects_quarantine_by_snapshot
                        .get(snapshot_key)
                        .and_then(|channels| channels.get(server))
                })
                .flatten()
                .cloned()
                .collect();
            (input_key.clone(), digests)
        })
        .collect()
}
/// What one resolved artifact needs to be staged into the store.
pub(super) struct ResolvedArtifactContext<'a> {
    config: &'a Config,
    store: &'a ArtifactStore,
    server: &'a str,
    groups: &'a BTreeMap<String, CandidateGroup>,
    base_cas_paths: &'a BaseCasPaths,
    store_index_writer: &'a Arc<StoreIndexWriter>,
}
/// Overlay one resolved artifact's file map onto the group's base file
/// map and record the result for every snapshot in the group. A
/// rejected artifact leaves the group unbuilt, so the local build runs
/// as it would without the cache.
pub(super) async fn apply_resolved_artifact(
    context: &ResolvedArtifactContext<'_>,
    input_key: &str,
    artifact: &pnpm_pnpr_client::VerifiedArtifact,
    side_effects_maps_by_snapshot: &mut SideEffectsMapsBySnapshot,
) {
    let Some(group) = context.groups.get(input_key) else { return };
    // See `SideEffectsDiff::is_empty`: an artifact with nothing to restore
    // must not stand in for the build.
    if artifact.payload.manifest.is_empty() {
        tracing::debug!(
            target: "pnpm::install",
            input_key,
            "remote side-effects artifact restores nothing; building locally instead",
        );
        return;
    }
    let Some((first_snapshot, _, _)) = group.snapshots.first() else { return };
    let Some(base) = context.base_cas_paths.get(first_snapshot) else { return };
    let staged = match stage_artifact(context, input_key, artifact, base).await {
        Ok(staged) => staged,
        Err((error, quarantine)) => {
            report_rejected_artifact(context, input_key, artifact, group, &error, quarantine).await;
            return;
        }
    };
    record_group(context, group, &staged.overlay, &staged.diff, side_effects_maps_by_snapshot)
        .await;
}
/// The artifact as a side-effects diff, with every added blob staged in
/// the CAFS, and its overlay over the group's base.
pub(super) struct StagedArtifact {
    overlay: SideEffectsOverlay,
    diff: SideEffectsDiff,
}
pub(super) async fn stage_artifact(
    context: &ResolvedArtifactContext<'_>,
    input_key: &str,
    artifact: &pnpm_pnpr_client::VerifiedArtifact,
    base: &pnpm_fs::CasPaths,
) -> Result<StagedArtifact, (String, bool)> {
    let mut downloaded = HashMap::<String, Vec<u8>>::new();
    let mut stored = HashMap::<(String, u32), pnpm_fs::StoreFile>::new();
    let mut added = HashMap::<String, CafsFileInfo>::new();
    let mut staged_modes = HashMap::<String, pnpm_fs::FileMode>::new();
    for file in &artifact.payload.manifest.added {
        let (blob, info) =
            stage_artifact_blob(context, artifact, file, &mut stored, &mut downloaded).await?;
        if let Some(mode) = blob.mode() {
            staged_modes.insert(file.path.clone(), mode);
        }
        added.insert(file.path.clone(), info);
    }
    let diff = remote_diff(context, artifact, added);
    // The same derivation a persisted row goes through, so a symlink the
    // artifact records is restored under the same rules or not at all.
    let overlay = side_effects_overlay(&context.config.store_dir, input_key, &diff, base)
        .ok_or_else(|| {
            ("the artifact records an entry that cannot be restored".to_string(), true)
        })?;
    for (name, mode) in staged_modes {
        if let Some(file) = overlay.files.get(&name) {
            file.record_mode(mode);
        }
    }
    Ok(StagedArtifact { overlay, diff })
}
pub(super) fn remote_diff(
    context: &ResolvedArtifactContext<'_>,
    artifact: &pnpm_pnpr_client::VerifiedArtifact,
    added: HashMap<String, CafsFileInfo>,
) -> SideEffectsDiff {
    SideEffectsDiff {
        added: Some(added),
        deleted: Some(artifact.payload.manifest.deleted.clone()),
        remote_origin: Some(RemoteSideEffectsOrigin {
            channel: context.server.to_string(),
            owner: artifact.payload.owner.clone(),
            signer_key_id: artifact.envelope.key_id.clone(),
            builder_profile: artifact.payload.builder_profile.clone(),
            envelope: artifact.envelope.clone(),
            verification: "verified".to_string(),
        }),
    }
}
/// Record the overlay for every snapshot in the group, locally and in
/// the store index.
pub(super) async fn record_group(
    context: &ResolvedArtifactContext<'_>,
    group: &CandidateGroup,
    overlay: &SideEffectsOverlay,
    diff: &SideEffectsDiff,
    side_effects_maps_by_snapshot: &mut SideEffectsMapsBySnapshot,
) {
    for (snapshot_key, local_cache_key, store_index_key) in &group.snapshots {
        insert_side_effects_map(
            side_effects_maps_by_snapshot,
            snapshot_key.clone(),
            local_cache_key.clone(),
            overlay.clone(),
        );
        context.store_index_writer.queue_remote_side_effects(
            store_index_key.clone(),
            local_cache_key.clone(),
            diff.clone(),
        )
        .await;
    }
}
pub(super) async fn report_rejected_artifact(
    context: &ResolvedArtifactContext<'_>,
    input_key: &str,
    artifact: &pnpm_pnpr_client::VerifiedArtifact,
    group: &CandidateGroup,
    error: &str,
    quarantine: bool,
) {
    if quarantine {
        quarantine_remote_side_effects(
            &RejectedArtifact {
                input_key: input_key.to_owned(),
                envelope_digest: artifact.envelope_digest.clone(),
                reason: error.to_owned(),
            },
            context.groups,
            context.server,
            context.store_index_writer,
        )
        .await;
    }
    tracing::warn!(
        target: "pnpm::install",
        package = %dependency_package(&group.candidate).name,
        %error,
        "remote side-effects artifact was rejected",
    );
}
/// The store path and CAFS record for one of the artifact's added
/// files: a blob this artifact already staged, one the store already
/// holds, or one downloaded now. The error's flag says whether the
/// failure is the artifact's fault, and so quarantines it.
pub(super) async fn stage_artifact_blob(
    context: &ResolvedArtifactContext<'_>,
    artifact: &pnpm_pnpr_client::VerifiedArtifact,
    file: &ArtifactFile,
    stored: &mut HashMap<(String, u32), pnpm_fs::StoreFile>,
    downloaded: &mut HashMap<String, Vec<u8>>,
) -> Result<(pnpm_fs::StoreFile, CafsFileInfo), (String, bool)> {
    let storage_key = (file.integrity.clone(), file.mode);
    let digest = blob_id(&file.integrity).map_err(|error| (error.to_string(), true))?;
    let info = |digest: String| CafsFileInfo {
        digest,
        mode: file.mode,
        size: file.size,
        checked_at: None,
    };
    if let Some(blob) = stored.get(&storage_key) {
        return Ok((blob.clone(), info(digest)));
    }
    if !downloaded.contains_key(&file.integrity) {
        if let Some(blob) = stored_blob(context.config, file, &digest).await? {
            stored.insert(storage_key, blob.clone());
            return Ok((blob, info(digest)));
        }
        let bytes = download_artifact_file(context, artifact, file).await?;
        downloaded.insert(file.integrity.clone(), bytes);
    }
    let executable = pnpm_fs::file_mode::is_executable(pnpm_fs::FileMode::from_mode(file.mode));
    let blob = context.config.store_dir
        .write_cas_file(&downloaded[&file.integrity], executable)
        .map_err(|error| (error.to_string(), false))?
        .file;
    stored.insert(storage_key, blob.clone());
    Ok((blob, info(digest)))
}
pub(super) async fn download_artifact_file(
    context: &ResolvedArtifactContext<'_>,
    artifact: &pnpm_pnpr_client::VerifiedArtifact,
    file: &ArtifactFile,
) -> Result<Vec<u8>, (String, bool)> {
    context.store
        .download_artifact_blob(
            &ArtifactBlobRequest {
                owner: artifact.payload.owner.clone(),
                integrity: file.integrity.clone(),
            },
            file.size,
        )
        .await
        .map_err(|error| {
            let quarantine = matches!(error, PnprClientError::Protocol(_));
            (error.to_string(), quarantine)
        })
}
/// The store's own copy of a blob, when it holds one.
///
/// A built package's files are mostly its own, and artifacts share
/// files with each other. The store addresses content by the digest the
/// manifest entry already carries, so anything it holds is the same
/// bytes and needs no transfer.
///
/// Both this lookup and the write in [`stage_artifact_blob`] address the
/// store by `is_executable`, so they cannot disagree about where a mode
/// belongs. The manifest only carries 0o644 and 0o755 today, but the
/// agreement must not rest on that.
pub(super) async fn stored_blob(
    config: &Config,
    file: &ArtifactFile,
    digest: &str,
) -> Result<Option<pnpm_fs::StoreFile>, (String, bool)> {
    let Some(path) = config.store_dir.cas_file_path_by_mode(digest, file.mode) else {
        return Ok(None);
    };
    if !store_holds(&path, digest).await.map_err(|error| (error, false))? {
        return Ok(None);
    }
    let metadata = tokio::fs::metadata(&path).await
        .ok()
        .filter(|metadata| metadata.len() == file.size);
    let Some(metadata) = metadata else {
        return Err((
            "stored shared artifact blob does not match its declared size".to_string(),
            true,
        ));
    };
    let mode = pnpm_fs::file_mode::metadata_mode(&metadata);
    Ok(Some(pnpm_fs::StoreFile::with_mode(path, mode)))
}
