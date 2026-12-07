use crate::{
    MavenError,
    xml::{
        XmlElement,
        escape_xml,
        parse_xml,
    },
};
use serde::{
    Deserialize,
    Serialize,
};
use std::{
    cmp::Ordering,
    fmt::Write as _,
};

/// Parsed `<metadata>` from an artifact-level `maven-metadata.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactMetadataXml {
    pub group_id: String,
    pub artifact_id: String,
    pub latest: Option<String>,
    pub release: Option<String>,
    pub last_updated: Option<String>,
    pub versions: Vec<String>,
}

/// Snapshot metadata stored for a `-SNAPSHOT` version directory.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SnapshotMetadata {
    pub timestamp: Option<String>,
    pub build_number: Option<u64>,
    pub local_copy: bool,
    pub last_updated: Option<String>,
    pub snapshot_versions: Vec<SnapshotVersion>,
}

/// One `<snapshotVersion>` entry inside snapshot `maven-metadata.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotVersion {
    pub classifier: Option<String>,
    pub extension: String,
    pub value: String,
    pub updated: String,
}

/// Coordinates plus parsed snapshot body from a `<version>-SNAPSHOT/maven-metadata.xml` upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSnapshotMetadata {
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
    pub snapshot: SnapshotMetadata,
}

/// Parses an artifact-level `maven-metadata.xml` document.
pub fn parse_artifact_metadata(bytes: &[u8]) -> Result<ArtifactMetadataXml, MavenError> {
    let root = parse_metadata_root(bytes)?;
    let group_id = required_text(&root, "groupId")?;
    let artifact_id = required_text(&root, "artifactId")?;
    let versioning = root.child("versioning");
    let latest = optional_text(versioning, "latest");
    let release = optional_text(versioning, "release");
    let last_updated = optional_text(versioning, "lastUpdated");
    let versions = versioning
        .and_then(|node| node.child("versions"))
        .map(|list| {
            list.children("version")
                .map(|node| node.text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Ok(ArtifactMetadataXml { group_id, artifact_id, latest, release, last_updated, versions })
}

/// Parses a snapshot-level `maven-metadata.xml` document.
pub fn parse_snapshot_metadata(bytes: &[u8]) -> Result<ParsedSnapshotMetadata, MavenError> {
    let root = parse_metadata_root(bytes)?;
    let group_id = required_text(&root, "groupId")?;
    let artifact_id = required_text(&root, "artifactId")?;
    let version = required_text(&root, "version")?;
    let snapshot = parse_snapshot_section(root.child("versioning"));
    Ok(ParsedSnapshotMetadata { group_id, artifact_id, version, snapshot })
}

/// Renders an artifact-level `maven-metadata.xml` document from sorted versions.
#[must_use]
pub fn render_artifact_metadata(
    group_id: &str,
    artifact_id: &str,
    mut ordered: Vec<&str>,
    last_updated: Option<&str>,
) -> String {
    ordered.sort_by(|left, right| compare_maven_versions(left, right));
    let latest = ordered.last().copied();
    let release = ordered
        .iter()
        .rev()
        .find(|version| !version.ends_with("-SNAPSHOT"))
        .copied();

    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<metadata>\n");
    let _ = writeln!(xml, "  <groupId>{}</groupId>", escape_xml(group_id));
    let _ = writeln!(xml, "  <artifactId>{}</artifactId>", escape_xml(artifact_id));
    xml.push_str("  <versioning>\n");
    if let Some(latest_ver) = latest {
        let _ = writeln!(xml, "    <latest>{}</latest>", escape_xml(latest_ver));
    }
    if let Some(release_ver) = release {
        let _ = writeln!(xml, "    <release>{}</release>", escape_xml(release_ver));
    }
    xml.push_str("    <versions>\n");
    for version in &ordered {
        let _ = writeln!(xml, "      <version>{}</version>", escape_xml(version));
    }
    xml.push_str("    </versions>\n");
    if let Some(updated) = last_updated {
        let _ = writeln!(xml, "    <lastUpdated>{}</lastUpdated>", escape_xml(updated));
    }
    xml.push_str("  </versioning>\n</metadata>\n");
    xml
}

/// Renders a snapshot-level `maven-metadata.xml` document.
#[must_use]
pub fn render_snapshot_metadata(
    group_id: &str,
    artifact_id: &str,
    version: &str,
    snap: &SnapshotMetadata,
) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<metadata modelVersion=\"1.1.0\">\n",
    );
    let _ = writeln!(xml, "  <groupId>{}</groupId>", escape_xml(group_id));
    let _ = writeln!(xml, "  <artifactId>{}</artifactId>", escape_xml(artifact_id));
    let _ = writeln!(xml, "  <version>{}</version>", escape_xml(version));
    xml.push_str("  <versioning>\n");
    write_snapshot_block(&mut xml, snap);
    if let Some(updated) = snap.last_updated.as_deref() {
        let _ = writeln!(xml, "    <lastUpdated>{}</lastUpdated>", escape_xml(updated));
    }
    write_snapshot_versions_block(&mut xml, &snap.snapshot_versions);
    xml.push_str("  </versioning>\n</metadata>\n");
    xml
}

/// Orders Maven version strings using Maven numeric/qualifier segment rules.
#[must_use]
pub fn compare_maven_versions(left: &str, right: &str) -> Ordering {
    let left_tokens = tokenize_version(left);
    let right_tokens = tokenize_version(right);
    for idx in 0..left_tokens.len().max(right_tokens.len()) {
        let lhs = left_tokens.get(idx);
        let rhs = right_tokens.get(idx);
        let ord = compare_token(lhs, rhs);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    left.cmp(right)
}

fn parse_metadata_root(bytes: &[u8]) -> Result<XmlElement, MavenError> {
    let root = parse_xml(bytes)?;
    if root.local_name() != "metadata" {
        return Err(MavenError::InvalidMetadata("root element must be <metadata>".to_owned()));
    }
    Ok(root)
}

fn required_text(root: &XmlElement, field: &str) -> Result<String, MavenError> {
    root.child_text(field)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| MavenError::InvalidMetadata(format!("metadata is missing <{field}>")))
}

fn optional_text(element: Option<&XmlElement>, field: &str) -> Option<String> {
    element
        .and_then(|node| node.child_text(field))
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn parse_snapshot_section(versioning: Option<&XmlElement>) -> SnapshotMetadata {
    let snapshot_el = versioning.and_then(|node| node.child("snapshot"));
    let timestamp = optional_text(snapshot_el, "timestamp");
    let build_number = optional_text(snapshot_el, "buildNumber")
        .as_deref()
        .map(str::parse::<u64>)
        .and_then(Result::ok);
    let local_copy = optional_text(snapshot_el, "localCopy").is_some_and(|text| text == "true");
    let last_updated = optional_text(versioning, "lastUpdated");
    let snapshot_versions = parse_snapshot_versions(versioning);
    SnapshotMetadata { timestamp, build_number, local_copy, last_updated, snapshot_versions }
}

fn parse_snapshot_versions(versioning: Option<&XmlElement>) -> Vec<SnapshotVersion> {
    let Some(list) = versioning.and_then(|node| node.child("snapshotVersions")) else {
        return Vec::new();
    };
    list.children("snapshotVersion")
        .filter_map(|entry| {
            let extension = entry
                .child_text("extension")
                .filter(|val| !val.is_empty())?
                .to_owned();
            let value = entry
                .child_text("value")
                .filter(|val| !val.is_empty())?
                .to_owned();
            let updated = entry
                .child_text("updated")
                .unwrap_or("")
                .to_owned();
            let classifier = entry
                .child_text("classifier")
                .filter(|val| !val.is_empty())
                .map(str::to_owned);
            Some(SnapshotVersion { classifier, extension, value, updated })
        })
        .collect()
}

fn write_snapshot_block(xml: &mut String, snap: &SnapshotMetadata) {
    if snap.timestamp.is_none() && snap.build_number.is_none() && !snap.local_copy {
        return;
    }
    xml.push_str("    <snapshot>\n");
    if let Some(timestamp) = snap.timestamp.as_deref() {
        let _ = writeln!(xml, "      <timestamp>{}</timestamp>", escape_xml(timestamp));
    }
    if let Some(build_number) = snap.build_number {
        let _ = writeln!(xml, "      <buildNumber>{build_number}</buildNumber>");
    }
    if snap.local_copy {
        xml.push_str("      <localCopy>true</localCopy>\n");
    }
    xml.push_str("    </snapshot>\n");
}

fn write_snapshot_versions_block(xml: &mut String, versions: &[SnapshotVersion]) {
    if versions.is_empty() {
        return;
    }
    xml.push_str("    <snapshotVersions>\n");
    for item in versions {
        xml.push_str("      <snapshotVersion>\n");
        if let Some(classifier) = item.classifier.as_deref() {
            let _ = writeln!(xml, "        <classifier>{}</classifier>", escape_xml(classifier));
        }
        let _ = writeln!(xml, "        <extension>{}</extension>", escape_xml(&item.extension));
        let _ = writeln!(xml, "        <value>{}</value>", escape_xml(&item.value));
        if !item.updated.is_empty() {
            let _ = writeln!(xml, "        <updated>{}</updated>", escape_xml(&item.updated));
        }
        xml.push_str("      </snapshotVersion>\n");
    }
    xml.push_str("    </snapshotVersions>\n");
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionToken {
    Numeric(u128),
    Qualifier(String),
}

fn tokenize_version(version: &str) -> Vec<VersionToken> {
    version
        .split(['.', '-'])
        .filter(|part| !part.is_empty())
        .map(|part| match part.parse::<u128>() {
            Ok(num) => VersionToken::Numeric(num),
            Err(_) => VersionToken::Qualifier(part.to_ascii_lowercase()),
        })
        .collect()
}

fn compare_token(left: Option<&VersionToken>, right: Option<&VersionToken>) -> Ordering {
    match (left, right) {
        (None, None) => Ordering::Equal,
        (Some(VersionToken::Numeric(0)), None) => Ordering::Equal,
        (None, Some(VersionToken::Numeric(0))) => Ordering::Equal,
        (Some(VersionToken::Numeric(_)), None) => Ordering::Greater,
        (None, Some(VersionToken::Numeric(_))) => Ordering::Less,
        (Some(VersionToken::Qualifier(q)), None) => qualifier_rank(q).cmp(&release_rank()),
        (None, Some(VersionToken::Qualifier(q))) => release_rank().cmp(&qualifier_rank(q)),
        (Some(a), Some(b)) => compare_present_tokens(a, b),
    }
}

fn compare_present_tokens(left: &VersionToken, right: &VersionToken) -> Ordering {
    match (left, right) {
        (VersionToken::Numeric(a), VersionToken::Numeric(b)) => a.cmp(b),
        (VersionToken::Numeric(_), VersionToken::Qualifier(_)) => Ordering::Greater,
        (VersionToken::Qualifier(_), VersionToken::Numeric(_)) => Ordering::Less,
        (VersionToken::Qualifier(a), VersionToken::Qualifier(b)) => qualifier_rank(a)
            .cmp(&qualifier_rank(b))
            .then_with(|| a.cmp(b)),
    }
}

const fn release_rank() -> u8 {
    6
}

fn qualifier_rank(qualifier: &str) -> u8 {
    match qualifier {
        "alpha" | "a" => 1,
        "beta" | "b" => 2,
        "milestone" | "m" => 3,
        "rc" | "cr" => 4,
        "snapshot" => 5,
        "" | "ga" | "final" | "release" => 6,
        "sp" => 7,
        _ => 6,
    }
}
