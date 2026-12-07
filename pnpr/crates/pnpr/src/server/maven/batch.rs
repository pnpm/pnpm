use super::{
    ECOSYSTEM,
    maven_timestamp_now,
    publication::{
        MavenTarget,
        authorize_maven_publish,
        bad_request,
        verify_artifact_payload,
    },
};
use crate::server::{
    AppState,
    documents::{
        HostedTarget,
        stage_hosted_artifacts,
    },
    ecosystem::sha256_hex,
    publishing::StagedPublish,
};
use base64::{
    Engine,
    engine::general_purpose::STANDARD as BASE64,
};
use pnpr_error::RegistryError;
use pnpr_maven::{
    ArtifactDigests,
    MavenArtifactFile,
    MavenDocument,
    is_snapshot_version,
    validate_version,
};
use pnpr_package_name::CanonicalPackageName;
use pnpr_policy::Identity;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

/// Batch publication of one Maven package version containing one or more files.
pub(in crate::server) struct MavenPublication {
    target: MavenTarget,
    version: String,
    files: Vec<MavenBatchUploadFile>,
}

struct MavenBatchUploadFile {
    filename: String,
    content: Vec<u8>,
    digests: ArtifactDigests,
}

impl MavenPublication {
    pub(in crate::server) fn new(
        target: MavenTarget,
        version: String,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<Self, RegistryError> {
        if files.is_empty() {
            return Err(bad_request("Maven publish entry must list at least one file"));
        }
        validate_version(&version).map_err(bad_request)?;
        let Some((group_id, artifact_id)) = target.key.as_str().split_once('/') else {
            return Err(bad_request("invalid Maven coordinates"));
        };
        let mut seen = BTreeSet::new();
        let mut validated = Vec::with_capacity(files.len());
        for (filename, content) in files {
            if !seen.insert(filename.clone()) {
                return Err(bad_request(format!("duplicate Maven filename {filename:?}")));
            }
            verify_artifact_payload(group_id, artifact_id, &version, &filename, &content)?;
            let digests = ArtifactDigests::compute_all(&content);
            validated.push(MavenBatchUploadFile { filename, content, digests });
        }
        Ok(Self { target, version, files: validated })
    }

    pub(in crate::server) fn key(&self) -> &CanonicalPackageName {
        &self.target.key
    }

    pub(in crate::server) fn namespace(&self) -> &str {
        &self.target.namespace
    }

    pub(in crate::server) async fn stage(
        self,
        state: &AppState,
    ) -> Result<StagedPublish, RegistryError> {
        let Some((group_id, artifact_id)) = self.target.key.as_str().split_once('/') else {
            return Err(bad_request("invalid Maven coordinates"));
        };
        let (addition, keys_and_bytes) = build_batch_addition(
            &self.target.key,
            group_id,
            artifact_id,
            &self.version,
            &self.files,
        );
        let incoming_digests: Vec<(String, ArtifactDigests)> = self.files
            .iter()
            .map(|file| (file.filename.clone(), file.digests.clone()))
            .collect();
        let file_refs: Vec<(&str, &[u8])> = keys_and_bytes
            .iter()
            .map(|(artifact_key, bytes)| (artifact_key.as_str(), *bytes))
            .collect();
        let hosted = HostedTarget {
            namespace: &self.target.namespace,
            registry: &self.target.registry,
            publisher: &self.target.publisher,
        };
        let version_ref = self.version.clone();
        stage_hosted_artifacts(
            state,
            &hosted,
            &self.target.key,
            &file_refs,
            &move |existing: &MavenDocument| {
                refuse_immutable_conflicts(existing, &version_ref, &incoming_digests)
            },
            addition,
        )
        .await
    }
}

pub(in crate::server) async fn parse_batch_maven_entry(
    state: &AppState,
    identity: &Identity,
    package: Value,
) -> Result<MavenPublication, RegistryError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct MavenEntry {
        group_id: String,
        artifact_id: String,
        version: String,
        #[serde(default)]
        files: Vec<MavenBatchFile>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct MavenBatchFile {
        filename: String,
        content: String,
        #[serde(default)]
        sha256_digest: Option<String>,
    }

    let entry: MavenEntry = serde_json::from_value(package)
        .map_err(|err| bad_request(format!("malformed Maven batch entry: {err}")))?;
    let key = CanonicalPackageName::parse(
        &format!("{}/{}", entry.group_id, entry.artifact_id),
        ECOSYSTEM,
    )?;
    let target = authorize_maven_publish(state, identity, None, &key).await?;
    let mut decoded = Vec::with_capacity(entry.files.len());
    for file in entry.files {
        let bytes = BASE64
            .decode(&file.content)
            .map_err(|err| bad_request(format!("`content` is not valid base64: {err}")))?;
        if file.sha256_digest
            .as_deref()
            .is_some_and(|declared| !declared.eq_ignore_ascii_case(&sha256_hex(&bytes)))
        {
            return Err(bad_request(format!("sha256Digest does not match {:?}", file.filename)));
        }
        decoded.push((file.filename, bytes));
    }
    MavenPublication::new(target, entry.version, decoded)
}

fn build_batch_addition<'files>(
    key: &CanonicalPackageName,
    group_id: &str,
    artifact_id: &str,
    version: &str,
    files: &'files [MavenBatchUploadFile],
) -> (MavenDocument, Vec<(String, &'files [u8])>) {
    let mut addition = MavenDocument::empty(key.as_str());
    addition.last_updated = Some(maven_timestamp_now());
    let mut keys_and_bytes = Vec::with_capacity(files.len());
    for file in files {
        let entry = MavenArtifactFile {
            filename: file.filename.clone(),
            size: file.content.len() as u64,
            digests: file.digests.clone(),
        };
        let part = MavenDocument::single_file_addition(
            group_id,
            artifact_id,
            version,
            entry,
            addition.last_updated.clone(),
        );
        addition.merge(part);
        keys_and_bytes.push((format!("{version}/{}", file.filename), file.content.as_slice()));
    }
    (addition, keys_and_bytes)
}

fn refuse_immutable_conflicts(
    existing: &MavenDocument,
    version: &str,
    files: &[(String, ArtifactDigests)],
) -> Result<(), RegistryError> {
    if is_snapshot_version(version) {
        return Ok(());
    }
    for (filename, digests) in files {
        if let Some(prev) = existing.find_file(version, filename)
            && prev.digests != *digests
        {
            return Err(RegistryError::AdminConflict {
                reason: format!("Maven release artifact {version}/{filename} is immutable"),
            });
        }
    }
    Ok(())
}
