use crate::{
    ArtifactDigests,
    SnapshotMetadata,
    metadata::{
        render_artifact_metadata,
        render_snapshot_metadata,
    },
};
use serde::{
    Deserialize,
    Serialize,
};
use std::collections::BTreeMap;

/// Schema version stored inside [`MavenDocument`].
pub const MAVEN_FORMAT_VERSION: u32 = 1;

/// Hosted package state document for one Maven `<groupId>/<artifactId>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MavenDocument {
    pub format_version: u32,
    pub name: String,
    pub group_id: String,
    pub artifact_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_updated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_digests: Option<ArtifactDigests>,
    #[serde(default)]
    pub versions: BTreeMap<String, MavenVersionEntry>,
    #[serde(default)]
    pub owners: Vec<String>,
}

/// Version directory within a hosted Maven artifact.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MavenVersionEntry {
    pub version: String,
    pub is_snapshot: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SnapshotMetadata>,
    pub files: BTreeMap<String, MavenArtifactFile>,
}

/// One uploaded artifact or metadata file inside a Maven version directory.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MavenArtifactFile {
    pub filename: String,
    pub size: u64,
    pub digests: ArtifactDigests,
}

impl MavenDocument {
    /// Creates an empty hosted document for a canonical `<groupId>/<artifactId>` name.
    #[must_use]
    pub fn empty(name: &str) -> Self {
        let (group_id, artifact_id) = name
            .split_once('/')
            .unwrap_or((name, ""));
        Self {
            format_version: MAVEN_FORMAT_VERSION,
            name: name.to_owned(),
            group_id: group_id.to_owned(),
            artifact_id: artifact_id.to_owned(),
            last_updated: None,
            metadata_digests: None,
            versions: BTreeMap::new(),
            owners: Vec::new(),
        }
    }

    /// Parses JSON bytes into a [`MavenDocument`].
    pub fn parse(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    /// Serializes this document to JSON bytes for document-store compatibility.
    #[must_use]
    #[expect(
        clippy::missing_panics_doc,
        reason = "every map in a Maven document has string keys, so it always serializes"
    )]
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("MavenDocument serialization cannot fail")
    }

    /// Constructs a single-file addition document for merging into hosted state.
    #[must_use]
    pub fn single_file_addition(
        group_id: &str,
        artifact_id: &str,
        version: &str,
        file: MavenArtifactFile,
        last_updated: Option<String>,
    ) -> Self {
        let mut doc = Self::empty(&format!("{group_id}/{artifact_id}"));
        doc.last_updated = last_updated;
        let mut files = BTreeMap::new();
        files.insert(file.filename.clone(), file);
        let entry = MavenVersionEntry {
            version: version.to_owned(),
            is_snapshot: crate::is_snapshot_version(version),
            snapshot: None,
            files,
        };
        doc.versions.insert(version.to_owned(), entry);
        doc
    }

    /// Constructs a snapshot `maven-metadata.xml` addition document for merging into hosted state.
    #[must_use]
    pub fn snapshot_metadata_addition(
        group_id: &str,
        artifact_id: &str,
        version: &str,
        snapshot: SnapshotMetadata,
    ) -> Self {
        let mut doc = Self::empty(&format!("{group_id}/{artifact_id}"));
        doc.last_updated.clone_from(&snapshot.last_updated);
        let entry = MavenVersionEntry {
            version: version.to_owned(),
            is_snapshot: true,
            snapshot: Some(snapshot),
            files: BTreeMap::new(),
        };
        doc.versions.insert(version.to_owned(), entry);
        doc
    }

    /// Merges an addition document into `self`. Returns `true` if anything changed.
    pub fn merge(&mut self, addition: Self) -> bool {
        let mut changed = false;
        if let Some(updated) = addition.last_updated
            && self.last_updated.as_deref() != Some(updated.as_str())
        {
            self.last_updated = Some(updated);
            changed = true;
        }
        if addition.metadata_digests.is_some() && addition.metadata_digests != self.metadata_digests
        {
            self.metadata_digests = addition.metadata_digests;
            changed = true;
        }
        for (version, entry) in addition.versions {
            changed |= self.merge_version(version, entry);
        }
        for owner in addition.owners {
            if !self.owners.contains(&owner) {
                self.owners.push(owner);
                changed = true;
            }
        }
        changed
    }

    /// Lists all version directory names present in this document.
    #[must_use]
    pub fn release_versions(&self) -> Vec<String> {
        self.versions.keys().cloned().collect()
    }

    #[must_use]
    pub fn find_file(&self, version: &str, filename: &str) -> Option<&MavenArtifactFile> {
        self.versions.get(version)?.files.get(filename)
    }

    /// Renders artifact-level `maven-metadata.xml` when at least one version exists.
    pub fn render_artifact_metadata(&self) -> Option<String> {
        if self.versions.is_empty() {
            return None;
        }
        let version_refs: Vec<&str> = self.versions
            .keys()
            .map(String::as_str)
            .collect();
        Some(render_artifact_metadata(
            &self.group_id,
            &self.artifact_id,
            version_refs,
            self.last_updated.as_deref(),
        ))
    }

    /// Renders snapshot-level `maven-metadata.xml` when `version` is a known snapshot.
    #[must_use]
    pub fn render_snapshot_metadata(&self, version: &str) -> Option<String> {
        let entry = self.versions.get(version)?;
        if !entry.is_snapshot {
            return None;
        }
        let snap = entry.snapshot.clone().unwrap_or_default();
        Some(render_snapshot_metadata(&self.group_id, &self.artifact_id, version, &snap))
    }

    fn merge_version(&mut self, version: String, entry: MavenVersionEntry) -> bool {
        let Some(existing) = self.versions.get_mut(&version) else {
            self.versions.insert(version, entry);
            return true;
        };
        let mut changed = false;
        if existing.is_snapshot && entry.snapshot.is_some() && existing.snapshot != entry.snapshot {
            existing.snapshot = entry.snapshot;
            changed = true;
        }
        for (filename, file) in entry.files {
            if existing.is_snapshot {
                changed |= replace_snapshot_file(existing, filename, file);
            } else if let std::collections::btree_map::Entry::Vacant(slot) = existing
                .files
                .entry(filename)
            {
                slot.insert(file);
                changed = true;
            }
        }
        changed
    }
}

fn replace_snapshot_file(
    existing: &mut MavenVersionEntry,
    filename: String,
    file: MavenArtifactFile,
) -> bool {
    if existing.files.get(&filename) == Some(&file) {
        return false;
    }
    existing.files.insert(filename, file);
    true
}
