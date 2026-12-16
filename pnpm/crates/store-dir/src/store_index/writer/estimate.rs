use super::WriteMsg;
use crate::store_index::{
    CafsFileInfo,
    PackageFilesIndex,
    RemoteSideEffectsOrigin,
    SideEffectsDiff,
};
use pnpm_shared_artifact_protocol::{
    BuilderProfile,
    OwnerScope,
    SignedArtifactEnvelope,
};
use std::collections::HashMap;

const FILE_ENTRY_OVERHEAD: usize = size_of::<String>() + size_of::<CafsFileInfo>() + 32;
const JSON_NODE_OVERHEAD: usize = size_of::<serde_json::Value>();
const JSON_MAP_ENTRY_OVERHEAD: usize = size_of::<String>() + size_of::<serde_json::Value>() + 16;

pub(super) fn estimated_msg_bytes(msg: &WriteMsg) -> usize {
    let heap = match msg {
        WriteMsg::Replace { key, value, alias } => {
            estimated_replace_bytes(key, value, alias.as_deref())
        }
        WriteMsg::SideEffectsUpload { key, cache_key, current_files, .. } => key
            .len()
            .saturating_add(cache_key.len())
            .saturating_add(estimated_files_bytes(current_files)),
        WriteMsg::RemoteSideEffects { key, cache_key, diff } => key
            .len()
            .saturating_add(cache_key.len())
            .saturating_add(estimated_diff_bytes(diff)),
        WriteMsg::ReadFilePaths { key, .. } => key.len(),
        WriteMsg::InvalidateSideEffects { key, cache_key, .. } => {
            key.len().saturating_add(cache_key.len())
        }
        WriteMsg::QuarantineRemoteSideEffects { key, channel, envelope_digest } => key
            .len()
            .saturating_add(channel.len())
            .saturating_add(envelope_digest.len()),
        WriteMsg::Alias { alias, target } => alias.len().saturating_add(target.len()),
    };
    size_of::<WriteMsg>().saturating_add(heap)
}

fn estimated_replace_bytes(key: &str, value: &PackageFilesIndex, alias: Option<&str>) -> usize {
    let manifest = value.manifest
        .as_ref()
        .map(estimated_json_bytes)
        .unwrap_or(0);
    let side_effects = value.side_effects
        .as_ref()
        .map(estimated_side_effects_bytes)
        .unwrap_or(0);
    let quarantine = value.remote_side_effects_quarantine
        .as_ref()
        .map(estimated_quarantine_bytes)
        .unwrap_or(0);
    let tar_integrity = value.tar_integrity
        .as_ref()
        .map(String::len)
        .unwrap_or(0);
    let alias_len = alias.map(str::len).unwrap_or(0);
    key.len()
        .saturating_add(alias_len)
        .saturating_add(value.algo.len())
        .saturating_add(tar_integrity)
        .saturating_add(manifest)
        .saturating_add(estimated_files_bytes(&value.files))
        .saturating_add(side_effects)
        .saturating_add(quarantine)
}

fn estimated_files_bytes(files: &HashMap<String, CafsFileInfo>) -> usize {
    files
        .iter()
        .fold(0usize, |total, (path, info)| {
            total
                .saturating_add(FILE_ENTRY_OVERHEAD)
                .saturating_add(path.len())
                .saturating_add(info.digest.len())
        })
}

fn estimated_side_effects_bytes(side_effects: &HashMap<String, SideEffectsDiff>) -> usize {
    side_effects
        .iter()
        .fold(0usize, |total, (cache_key, diff)| {
            total
                .saturating_add(size_of::<(String, SideEffectsDiff)>())
                .saturating_add(cache_key.len())
                .saturating_add(estimated_diff_bytes(diff))
        })
}

fn estimated_diff_bytes(diff: &SideEffectsDiff) -> usize {
    let added = diff.added
        .as_ref()
        .map(estimated_files_bytes)
        .unwrap_or(0);
    let deleted = diff.deleted
        .as_deref()
        .map(estimated_string_slice_bytes)
        .unwrap_or(0);
    let remote_origin = diff.remote_origin
        .as_ref()
        .map(estimated_remote_origin_bytes)
        .unwrap_or(0);
    added.saturating_add(deleted).saturating_add(remote_origin)
}

fn estimated_remote_origin_bytes(origin: &RemoteSideEffectsOrigin) -> usize {
    size_of::<RemoteSideEffectsOrigin>()
        .saturating_add(origin.channel.len())
        .saturating_add(origin.signer_key_id.len())
        .saturating_add(origin.verification.len())
        .saturating_add(estimated_owner_bytes(&origin.owner))
        .saturating_add(estimated_builder_profile_bytes(&origin.builder_profile))
        .saturating_add(estimated_envelope_bytes(&origin.envelope))
}

fn estimated_owner_bytes(owner: &OwnerScope) -> usize {
    match owner {
        OwnerScope::Organization { name } => name.len(),
        OwnerScope::Publisher { package } => package.len(),
    }
}

fn estimated_builder_profile_bytes(profile: &BuilderProfile) -> usize {
    let image_digest = profile.image_digest
        .as_ref()
        .map(String::len)
        .unwrap_or(0);
    let environment = profile.environment
        .iter()
        .fold(0usize, |total, (key, value)| {
            total
                .saturating_add(size_of::<(String, String)>() + 32)
                .saturating_add(key.len())
                .saturating_add(value.len())
        });
    image_digest.saturating_add(profile.architecture_baseline.len()).saturating_add(environment)
}

fn estimated_envelope_bytes(envelope: &SignedArtifactEnvelope) -> usize {
    envelope.algorithm
        .len()
        .saturating_add(envelope.key_id.len())
        .saturating_add(envelope.payload.len())
        .saturating_add(envelope.signature.len())
}

fn estimated_quarantine_bytes(quarantine: &HashMap<String, Vec<String>>) -> usize {
    quarantine
        .iter()
        .fold(0usize, |total, (channel, digests)| {
            total
                .saturating_add(size_of::<(String, Vec<String>)>())
                .saturating_add(channel.len())
                .saturating_add(estimated_string_slice_bytes(digests))
        })
}

fn estimated_string_slice_bytes(items: &[String]) -> usize {
    items
        .iter()
        .fold(0usize, |total, item| {
            total
                .saturating_add(size_of::<String>())
                .saturating_add(item.len())
        })
}

fn estimated_json_bytes(root: &serde_json::Value) -> usize {
    let mut total = JSON_NODE_OVERHEAD;
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node {
            serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
            }
            serde_json::Value::String(text) => {
                total = total.saturating_add(text.len());
            }
            serde_json::Value::Array(items) => {
                total = total.saturating_add(items.len().saturating_mul(JSON_NODE_OVERHEAD));
                stack.extend(items);
            }
            serde_json::Value::Object(map) => {
                total = total.saturating_add(map.len().saturating_mul(JSON_MAP_ENTRY_OVERHEAD));
                total = map
                    .keys()
                    .fold(total, |acc, key| acc.saturating_add(key.len()));
                stack.extend(map.values());
            }
        }
    }
    total
}
