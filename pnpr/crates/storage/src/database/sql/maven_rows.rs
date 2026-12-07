//! Maven artifact documents decomposed into `packages`, `maven_versions`,
//! `maven_files`, and `maven_removed_files`.

pub(super) use codec::{
    assemble,
    view_queries,
};

mod codec;

use super::{
    PackageKey,
    adapter::{
        self,
        Query,
        Row,
    },
    cargo_rows::{
        self,
        bad_request,
    },
    commit::{
        self,
        Commit,
        PackageRow,
        parse_json,
    },
    removed,
    to_column,
};
use pnpr_error::{
    RegistryError,
    Result,
};
use pnpr_package_name::Ecosystem;
use serde::{
    Deserialize,
    Serialize,
};
use serde_json::{
    Map,
    Value,
};
use std::collections::{
    BTreeMap,
    BTreeSet,
};

pub(super) const MAVEN_STATE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MavenEnvelope {
    name: String,
    group_id: String,
    artifact_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_updated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metadata_digests: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    owners: Vec<String>,
}

pub(super) struct StoredMaven {
    versions: BTreeMap<String, StoredMavenVersion>,
    files: BTreeMap<(String, String), StoredMavenFile>,
    removed_files: BTreeSet<(String, String)>,
}

struct StoredMavenVersion {
    position: i64,
    last_updated: String,
    snapshot: Option<Value>,
}

struct StoredMavenFile {
    position: i64,
    entry: Map<String, Value>,
}

struct MavenRows {
    state_version: u32,
    envelope: MavenEnvelope,
    versions: Vec<IncomingMavenVersion>,
    files: Vec<IncomingMavenFile>,
}

struct IncomingMavenVersion {
    version: String,
    last_updated: String,
    snapshot: Option<Value>,
}

struct IncomingMavenFile {
    version: String,
    filename: String,
    entry: Map<String, Value>,
}

pub(super) fn queries(key: &PackageKey) -> [Query<'_>; 3] {
    let (namespace, name) = key.params_in(Ecosystem::Maven);
    [
        query!(
            "SELECT version, position, last_updated, snapshot FROM maven_versions
             WHERE namespace = ?1 AND name = ?2 ORDER BY position",
            namespace,
            name,
        ),
        query!(
            "SELECT version, filename, position, entry FROM maven_files
             WHERE namespace = ?1 AND name = ?2 ORDER BY position",
            namespace,
            name,
        ),
        query!(
            "SELECT version, filename FROM maven_removed_files
             WHERE namespace = ?1 AND name = ?2",
            namespace,
            name,
        ),
    ]
}

pub(super) fn from_rows(
    version_rows: Vec<Row>,
    file_rows: Vec<Row>,
    removed_rows: Vec<Row>,
) -> Result<StoredMaven> {
    let mut versions = BTreeMap::new();
    for mut row in version_rows {
        let version: String = row.get(0)?;
        let position: i64 = row.get(1)?;
        let last_updated: String = row.get(2)?;
        let snapshot = row
            .get::<Option<String>>(3)?
            .map(|raw| parse_json(&raw))
            .transpose()?;
        versions.insert(version, StoredMavenVersion { position, last_updated, snapshot });
    }
    let mut files = BTreeMap::new();
    for mut row in file_rows {
        let version: String = row.get(0)?;
        let filename: String = row.get(1)?;
        let position: i64 = row.get(2)?;
        let entry: Map<String, Value> = parse_json(&row.get::<String>(3)?)?;
        files.insert((version, filename), StoredMavenFile { position, entry });
    }
    let removed_files = removed_rows
        .into_iter()
        .map(|mut row| Ok((row.get(0)?, row.get(1)?)))
        .collect::<Result<_>>()?;
    Ok(StoredMaven { versions, files, removed_files })
}

pub(super) fn apply(
    commit: &Commit<'_>,
    row: Option<&PackageRow>,
    mut stored: StoredMaven,
    bytes: &[u8],
    principal: Option<&str>,
) -> Result<bool> {
    let Some(incoming) = codec::decompose(commit.key, bytes)? else {
        return clear_package(commit, row, principal);
    };
    validate_incoming(&stored, &incoming)?;
    let mut changed = commit.write_envelope(row, incoming.state_version, &incoming.envelope)?;
    changed |= sync_versions(commit, &mut stored.versions, incoming.versions)?;
    changed |= sync_files(commit, &mut stored.files, incoming.files)?;
    changed |= retire_dropped_files(commit, &stored.files)?;
    changed |= prune_empty_versions(commit, &stored.versions)?;
    Ok(changed)
}

fn clear_package(
    commit: &Commit<'_>,
    row: Option<&PackageRow>,
    principal: Option<&str>,
) -> Result<bool> {
    let Some(current) = row else { return Ok(false) };
    removed::record_package(commit.transaction, commit.key, &current.state, principal)?;
    let (namespace, name) = commit.key.params_in(Ecosystem::Maven);
    commit.transaction.execute(
        removed::RECORD_REMOVED_MAVEN_FILES.get(commit.transaction.dialect()),
        params![namespace, name, to_column(commit.generation)],
    )?;
    commit.transaction.execute(
        "DELETE FROM maven_files WHERE namespace = ?1 AND name = ?2",
        params![namespace, name],
    )?;
    commit.transaction.execute(
        "DELETE FROM maven_versions WHERE namespace = ?1 AND name = ?2",
        params![namespace, name],
    )?;
    commit.transaction.execute(
        "DELETE FROM artifact_blobs WHERE namespace = ?1 AND ecosystem = 'maven' AND name = ?2",
        params![namespace, name],
    )?;
    commit.delete_state()?;
    Ok(true)
}

fn validate_incoming(stored: &StoredMaven, incoming: &MavenRows) -> Result<()> {
    for file in &incoming.files {
        let key = (file.version.clone(), file.filename.clone());
        if !is_snapshot(&file.version) && stored.removed_files.contains(&key) {
            return Err(file_exists(&file.version, &file.filename));
        }
        if !is_snapshot(&file.version)
            && let Some(existing) = stored.files.get(&key)
            && existing.entry != file.entry
        {
            return Err(file_exists(&file.version, &file.filename));
        }
    }
    Ok(())
}

fn sync_versions(
    commit: &Commit<'_>,
    stored: &mut BTreeMap<String, StoredMavenVersion>,
    incoming: Vec<IncomingMavenVersion>,
) -> Result<bool> {
    let mut changed = false;
    let mut max_pos = stored
        .values()
        .map(|val| val.position)
        .max()
        .unwrap_or(-1);
    for item in incoming {
        if let Some(existing) = stored.remove(&item.version) {
            changed |= update_version(commit, &existing, &item)?;
        } else {
            max_pos += 1;
            insert_version(commit, &item, max_pos)?;
            changed = true;
        }
    }
    Ok(changed)
}

fn update_version(
    commit: &Commit<'_>,
    existing: &StoredMavenVersion,
    incoming: &IncomingMavenVersion,
) -> Result<bool> {
    if !is_snapshot(&incoming.version)
        || (existing.snapshot == incoming.snapshot
            && existing.last_updated == incoming.last_updated)
    {
        return Ok(false);
    }
    let (namespace, name) = commit.key.params_in(Ecosystem::Maven);
    let snapshot_json = incoming.snapshot
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    commit.transaction.execute(
        "UPDATE maven_versions SET last_updated = ?4, snapshot = ?5
         WHERE namespace = ?1 AND name = ?2 AND version = ?3",
        params![
            namespace,
            name,
            &incoming.version,
            &incoming.last_updated,
            snapshot_json.as_deref(),
        ],
    )?;
    Ok(true)
}

fn insert_version(commit: &Commit<'_>, item: &IncomingMavenVersion, position: i64) -> Result<()> {
    let (namespace, name) = commit.key.params_in(Ecosystem::Maven);
    let snapshot_json = item.snapshot
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    commit.transaction.execute(
        "INSERT INTO maven_versions (namespace, name, version, position, last_updated, snapshot)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            namespace,
            name,
            &item.version,
            position,
            &item.last_updated,
            snapshot_json.as_deref(),
        ],
    )
}

fn sync_files(
    commit: &Commit<'_>,
    stored: &mut BTreeMap<(String, String), StoredMavenFile>,
    incoming: Vec<IncomingMavenFile>,
) -> Result<bool> {
    let mut changed = false;
    let mut max_pos = stored
        .values()
        .map(|val| val.position)
        .max()
        .unwrap_or(-1);
    for item in incoming {
        let key = (item.version.clone(), item.filename.clone());
        if let Some(existing) = stored.remove(&key) {
            if is_snapshot(&item.version) && existing.entry != item.entry {
                update_snapshot_file(commit, &item)?;
                changed = true;
            }
        } else {
            max_pos += 1;
            insert_file(commit, &item, max_pos)?;
            changed = true;
        }
    }
    Ok(changed)
}

fn update_snapshot_file(commit: &Commit<'_>, item: &IncomingMavenFile) -> Result<()> {
    let (namespace, name) = commit.key.params_in(Ecosystem::Maven);
    let entry_json = serde_json::to_string(&item.entry)?;
    commit.transaction.execute(
        "UPDATE maven_files SET entry = ?5
         WHERE namespace = ?1 AND name = ?2 AND version = ?3 AND filename = ?4",
        params![namespace, name, &item.version, &item.filename, &entry_json],
    )?;
    // Drop the stale blob mapping so the commit fence maps the updated snapshot bytes cleanly.
    let artifact_key = format!("{}/{}", item.version, item.filename);
    commit.transaction.execute(
        "DELETE FROM artifact_blobs
         WHERE namespace = ?1 AND ecosystem = 'maven' AND name = ?2 AND artifact = ?3",
        params![namespace, name, &artifact_key],
    )
}

fn insert_file(commit: &Commit<'_>, item: &IncomingMavenFile, position: i64) -> Result<()> {
    let (namespace, name) = commit.key.params_in(Ecosystem::Maven);
    let entry_json = serde_json::to_string(&item.entry)?;
    commit.transaction.execute(
        "INSERT INTO maven_files (namespace, name, version, filename, position, entry)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![namespace, name, &item.version, &item.filename, position, &entry_json],
    )
}

fn retire_dropped_files(
    commit: &Commit<'_>,
    dropped: &BTreeMap<(String, String), StoredMavenFile>,
) -> Result<bool> {
    if dropped.is_empty() {
        return Ok(false);
    }
    let (namespace, name) = commit.key.params_in(Ecosystem::Maven);
    let generation = to_column(commit.generation);
    for (version, filename) in dropped.keys() {
        if !is_snapshot(version) {
            commit.transaction.execute(
                removed::RECORD_REMOVED_MAVEN_FILE.get(commit.transaction.dialect()),
                params![namespace, name, version, filename, generation],
            )?;
        }
        commit.transaction.execute(
            "DELETE FROM maven_files
             WHERE namespace = ?1 AND name = ?2 AND version = ?3 AND filename = ?4",
            params![namespace, name, version, filename],
        )?;
        let artifact_key = format!("{version}/{filename}");
        commit.transaction.execute(
            "DELETE FROM artifact_blobs
             WHERE namespace = ?1 AND ecosystem = 'maven' AND name = ?2 AND artifact = ?3",
            params![namespace, name, &artifact_key],
        )?;
    }
    Ok(true)
}

fn prune_empty_versions(
    commit: &Commit<'_>,
    dropped_versions: &BTreeMap<String, StoredMavenVersion>,
) -> Result<bool> {
    if dropped_versions.is_empty() {
        return Ok(false);
    }
    let (namespace, name) = commit.key.params_in(Ecosystem::Maven);
    for version in dropped_versions.keys() {
        commit.transaction.execute(
            "DELETE FROM maven_versions WHERE namespace = ?1 AND name = ?2 AND version = ?3",
            params![namespace, name, version],
        )?;
    }
    Ok(true)
}

fn is_snapshot(version: &str) -> bool {
    version
        .strip_suffix("-SNAPSHOT")
        .is_some_and(|prefix| !prefix.is_empty())
}

fn file_exists(version: &str, filename: &str) -> RegistryError {
    RegistryError::BadRequest {
        reason: format!("Maven release file already exists: {version}/{filename}"),
    }
}
