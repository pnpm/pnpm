use super::{
    super::{
        PackageKey,
        adapter::{
            Query,
            Row,
        },
        cargo_rows::{
            bad_request,
            take_optional_string,
            take_owners,
        },
        commit::{
            PackageRow,
            parse_json,
        },
    },
    IncomingMavenFile,
    IncomingMavenVersion,
    MAVEN_STATE_VERSION,
    MavenEnvelope,
    MavenRows,
    adapter::Connection,
    cargo_rows::{
        check_format_version,
        insert_owners,
    },
    is_snapshot,
};
use pnpr_error::Result;
use pnpr_package_name::Ecosystem;
use serde_json::{
    Map,
    Value,
};
use std::collections::BTreeMap;

pub(in crate::database::sql) fn decompose(
    key: &PackageKey,
    bytes: &[u8],
) -> Result<Option<MavenRows>> {
    if bytes.is_empty() {
        return Ok(None);
    }
    let Value::Object(mut doc) = serde_json::from_slice(bytes)? else {
        return Err(bad_request("a Maven package document must be an object".to_owned()));
    };
    let state_version = check_format_version(key, &doc, MAVEN_STATE_VERSION)?;
    let envelope = decompose_envelope(key, &mut doc)?;
    let (versions, files) =
        parse_versions(doc.remove("versions"), envelope.last_updated.as_deref())?;
    Ok(Some(MavenRows { state_version, envelope, versions, files }))
}

fn decompose_envelope(key: &PackageKey, doc: &mut Map<String, Value>) -> Result<MavenEnvelope> {
    let name = take_optional_string(doc, "name")?.unwrap_or_else(|| key.name.clone());
    let (default_group, default_artifact) = name
        .split_once('/')
        .unwrap_or((name.as_str(), ""));
    let group_id =
        take_optional_string(doc, "groupId")?.unwrap_or_else(|| default_group.to_owned());
    let artifact_id =
        take_optional_string(doc, "artifactId")?.unwrap_or_else(|| default_artifact.to_owned());
    let last_updated = take_optional_string(doc, "lastUpdated")?;
    let metadata_digests = doc
        .remove("metadataDigests")
        .filter(|val| !val.is_null());
    let owners = take_owners(doc)?;
    Ok(MavenEnvelope { name, group_id, artifact_id, last_updated, metadata_digests, owners })
}

fn parse_versions(
    raw: Option<Value>,
    package_updated: Option<&str>,
) -> Result<(Vec<IncomingMavenVersion>, Vec<IncomingMavenFile>)> {
    let Some(raw) = raw else {
        return Ok((Vec::new(), Vec::new()));
    };
    let Value::Object(map) = raw else {
        return Err(bad_request("Maven `versions` must be an object".to_owned()));
    };
    let mut versions = Vec::with_capacity(map.len());
    let mut files = Vec::new();
    for (version, value) in map {
        let (ver, ver_files) = parse_version_entry(&version, value, package_updated)?;
        versions.push(ver);
        files.extend(ver_files);
    }
    Ok((versions, files))
}

fn parse_version_entry(
    version: &str,
    value: Value,
    package_updated: Option<&str>,
) -> Result<(IncomingMavenVersion, Vec<IncomingMavenFile>)> {
    let Value::Object(mut obj) = value else {
        return Err(bad_request("Maven version entry must be an object".to_owned()));
    };
    let snapshot = obj
        .remove("snapshot")
        .filter(|val| !val.is_null());
    let last_updated = snapshot
        .as_ref()
        .and_then(|val| val.get("lastUpdated"))
        .and_then(Value::as_str)
        .or(package_updated)
        .unwrap_or("")
        .to_owned();
    let files = parse_version_files(version, obj.remove("files"))?;
    let ver = IncomingMavenVersion { version: version.to_owned(), last_updated, snapshot };
    Ok((ver, files))
}

fn parse_version_files(version: &str, raw: Option<Value>) -> Result<Vec<IncomingMavenFile>> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let Value::Object(map) = raw else {
        return Err(bad_request("Maven version `files` must be an object".to_owned()));
    };
    map.into_iter()
        .map(|(filename, entry_val)| {
            let Value::Object(entry) = entry_val else {
                return Err(bad_request("Maven file entry must be an object".to_owned()));
            };
            Ok(IncomingMavenFile { version: version.to_owned(), filename, entry })
        })
        .collect()
}

pub(in crate::database::sql) fn view_queries<'query>(
    key: &'query PackageKey,
    unless: &'query i64,
) -> [Query<'query>; 2] {
    let (namespace, name) = key.params_in(Ecosystem::Maven);
    [
        query!(
            "SELECT v.version, v.snapshot FROM packages p
             JOIN maven_versions v ON v.namespace = p.namespace AND v.name = p.name
             WHERE p.namespace = ?1 AND p.ecosystem = 'maven' AND p.name = ?2 AND p.generation <> ?3
             ORDER BY v.position",
            namespace,
            name,
            unless,
        ),
        query!(
            "SELECT f.version, f.filename, f.entry FROM packages p
             JOIN maven_files f ON f.namespace = p.namespace AND f.name = p.name
             WHERE p.namespace = ?1 AND p.ecosystem = 'maven' AND p.name = ?2 AND p.generation <> ?3
             ORDER BY f.position",
            namespace,
            name,
            unless,
        ),
    ]
}

pub(in crate::database::sql) fn assemble(
    connection: &dyn Connection,
    key: &PackageKey,
    package: &PackageRow,
    listed: Option<(Vec<Row>, Vec<Row>)>,
    no_generation: i64,
) -> Result<Vec<u8>> {
    let envelope: MavenEnvelope = serde_json::from_slice(&package.state)?;
    let (version_rows, file_rows) = if let Some(pair) = listed {
        pair
    } else {
        let mut results = connection
            .query_all(&view_queries(key, &no_generation))?
            .into_iter();
        (results.next().unwrap_or_default(), results.next().unwrap_or_default())
    };
    let mut files_by_ver = group_files_by_version(file_rows)?;
    let versions = render_versions_map(version_rows, &mut files_by_ver)?;
    let mut rendered = Map::new();
    rendered.insert("formatVersion".to_string(), Value::from(package.state_version));
    rendered.insert("name".to_string(), Value::String(envelope.name));
    rendered.insert("groupId".to_string(), Value::String(envelope.group_id));
    rendered.insert("artifactId".to_string(), Value::String(envelope.artifact_id));
    if let Some(updated) = envelope.last_updated {
        rendered.insert("lastUpdated".to_string(), Value::String(updated));
    }
    if let Some(digests) = envelope.metadata_digests {
        rendered.insert("metadataDigests".to_string(), digests);
    }
    rendered.insert("versions".to_string(), Value::Object(versions));
    insert_owners(&mut rendered, envelope.owners);
    Ok(serde_json::to_vec(&rendered)?)
}

fn group_files_by_version(rows: Vec<Row>) -> Result<BTreeMap<String, Map<String, Value>>> {
    let mut by_ver: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for mut row in rows {
        let version: String = row.get(0)?;
        let filename: String = row.get(1)?;
        let entry: Map<String, Value> = parse_json(&row.get::<String>(2)?)?;
        by_ver
            .entry(version)
            .or_default()
            .insert(filename, Value::Object(entry));
    }
    Ok(by_ver)
}

fn render_versions_map(
    rows: Vec<Row>,
    files_by_ver: &mut BTreeMap<String, Map<String, Value>>,
) -> Result<Map<String, Value>> {
    let mut map = Map::new();
    for mut row in rows {
        let version: String = row.get(0)?;
        let snapshot: Option<Value> = row
            .get::<Option<String>>(1)?
            .map(|raw| parse_json(&raw))
            .transpose()?;
        let files = files_by_ver.remove(&version).unwrap_or_default();
        let mut entry = Map::new();
        entry.insert("version".to_string(), Value::String(version.clone()));
        entry.insert("isSnapshot".to_string(), Value::Bool(is_snapshot(&version)));
        if let Some(snap) = snapshot {
            entry.insert("snapshot".to_string(), snap);
        }
        entry.insert("files".to_string(), Value::Object(files));
        map.insert(version, Value::Object(entry));
    }
    Ok(map)
}
